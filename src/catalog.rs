//! Catalog product management through the linked account's owner GraphQL flow.
//!
//! The current Baileys business implementation documents the product queries,
//! owner nonce exchange, media type and three mutation shapes. Keep these
//! operations on the current account; no caller-supplied token, actor or JID.
use std::time::Duration;

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::wacore::iq::business::{
    CatalogNonceRequestSpec, CatalogNonceStatus, parse_catalog_nonce_notification,
};
use whatsapp_rust::wacore::iq::mex_operations::{query_catalog, query_catalog_product};
use whatsapp_rust::{NodeBuilder, NodeFilter};

use crate::account::{CatalogPage, CatalogProduct, validate_profile_jpeg};
use crate::transport::{CatalogScope, ErrorKind, TransportError, TransportManager};

type Result<T> = std::result::Result<T, TransportError>;
const MAX_IMAGES: usize = 10;
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_PRICE: i64 = 9_007_199_254_740_991;
const GRAPH_ENDPOINT: &str = "https://graph.facebook.com/graphql";
const ADD_PRODUCT_DOC: &str = "24249359867999500";
const EDIT_PRODUCT_DOC: &str = "9889773371084956";
const DELETE_PRODUCT_DOC: &str = "9376108569185474";

fn invalid(message: &'static str) -> TransportError {
    TransportError::new(ErrorKind::InvalidInput, message)
}
fn unavailable(message: &'static str) -> TransportError {
    TransportError::new(ErrorKind::Unavailable, message)
}
fn uncertain() -> TransportError {
    unavailable(
        "WhatsApp catalog mutation outcome is unconfirmed; refresh the catalog before retrying",
    )
}

#[derive(Clone, Deserialize, JsonSchema)]
pub struct CatalogImageInput {
    pub url: Option<String>,
    pub jpeg_base64: Option<String>,
}

#[derive(Clone, Deserialize, JsonSchema)]
pub struct CatalogProductInput {
    pub name: String,
    pub description: Option<String>,
    pub retailer_id: Option<String>,
    pub url: Option<String>,
    pub price_amount_1000: Option<i64>,
    pub currency: Option<String>,
    pub is_hidden: Option<bool>,
    pub country_code_origin: Option<String>,
    pub origin_exempt: Option<bool>,
    pub images: Vec<CatalogImageInput>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogDeleteResult {
    pub status: String,
    pub deleted: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogAuthorization {
    pub authorized: bool,
}

enum PreparedImage {
    Existing(String),
    Jpeg(Vec<u8>),
}

pub(crate) fn trusted_image_url(value: &str) -> bool {
    if value.len() > 8192
        || value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        || value.contains('\\')
    {
        return false;
    }
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let Some((host, path)) = rest.split_once('/') else {
        return false;
    };
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('#')
        && valid_dns_host(host)
        && (trusted_media_host(host)
            || host.to_ascii_lowercase().ends_with(".fbcdn.net")
            || host.to_ascii_lowercase().ends_with(".fbsbx.com"))
}

fn trusted_media_host(host: &str) -> bool {
    valid_dns_host(host)
        && host.to_ascii_lowercase().ends_with(".whatsapp.net")
        && !host.eq_ignore_ascii_case("a.whatsapp.net")
}

fn valid_dns_host(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn raw_upload_url(host: &str, auth: &str, data: &[u8]) -> Result<String> {
    if !trusted_media_host(host) || auth.is_empty() || auth.len() > 8192 {
        return Err(unavailable(
            "WhatsApp did not provide a trusted catalog image upload endpoint",
        ));
    }
    let hash = URL_SAFE_NO_PAD.encode(Sha256::digest(data));
    Ok(format!(
        "https://{host}/product/image/{hash}?auth={}&token={hash}",
        utf8_percent_encode(auth, NON_ALPHANUMERIC)
    ))
}

fn decode_raw_upload(body: &[u8]) -> Result<String> {
    if body.len() > 65536 {
        return Err(unavailable(
            "WhatsApp catalog image upload response was not recognized",
        ));
    }
    let data: Value = serde_json::from_slice(body)
        .map_err(|_| unavailable("WhatsApp catalog image upload response was not recognized"))?;
    let path = data
        .get("direct_path")
        .and_then(Value::as_str)
        .filter(|value| value.starts_with('/') && !value.starts_with("//") && !value.contains('#'))
        .ok_or_else(|| unavailable("WhatsApp did not return a catalog image upload path"))?;
    let url = format!("https://mmg.whatsapp.net{path}");
    if !trusted_image_url(&url) {
        return Err(unavailable(
            "WhatsApp returned an unrecognized catalog upload address",
        ));
    }
    Ok(url)
}

fn optional_text(value: Option<String>, max: usize) -> Result<Option<String>> {
    value
        .map(|value| {
            let text = value.trim();
            if text.len() > max
                || text
                    .chars()
                    .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
            {
                return Err(invalid(
                    "Catalog product text is too long or contains invalid characters",
                ));
            }
            Ok((!text.is_empty()).then(|| text.to_owned()))
        })
        .transpose()
        .map(Option::flatten)
}

fn normalize_fields(
    mut input: CatalogProductInput,
) -> Result<(CatalogProductInput, Vec<PreparedImage>)> {
    input.name = optional_text(Some(input.name), 256)?
        .ok_or_else(|| invalid("Enter a catalog product name"))?;
    input.description = optional_text(input.description, 5000)?;
    input.retailer_id = optional_text(input.retailer_id, 256)?;
    input.url = optional_text(input.url, 2048)?;
    if let Some(url) = &input.url {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"));
        let host = rest.and_then(|rest| rest.split(['/', '?', '#']).next());
        if host.is_none_or(|host| host.is_empty() || host.contains('@'))
            || url.chars().any(char::is_whitespace)
            || url.contains('\\')
        {
            return Err(invalid("Catalog website must be an HTTP or HTTPS URL"));
        }
    }
    if let Some(currency) = input.currency.as_mut() {
        *currency = currency.trim().to_ascii_uppercase();
    }
    match (&input.price_amount_1000, &input.currency) {
        (None, None) => {}
        (Some(price), Some(currency))
            if (0..=MAX_PRICE).contains(price)
                && currency.len() == 3
                && currency.bytes().all(|b| b.is_ascii_uppercase()) => {}
        _ => {
            return Err(invalid(
                "Provide a non-negative price in thousandths and a three-letter currency together",
            ));
        }
    }
    if let Some(origin) = input.country_code_origin.as_mut() {
        *origin = origin.trim().to_ascii_uppercase();
        if origin.len() != 2 || !origin.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(invalid(
                "Country of origin must be a two-letter country code",
            ));
        }
    }
    if input.origin_exempt == Some(true) && input.country_code_origin.is_some() {
        return Err(invalid(
            "Choose a country of origin or explicit exemption, not both",
        ));
    }
    if !(1..=MAX_IMAGES).contains(&input.images.len()) {
        return Err(invalid("Provide one to ten catalog product images"));
    }
    let mut total = 0;
    let mut prepared = Vec::new();
    for image in std::mem::take(&mut input.images) {
        match (image.url, image.jpeg_base64) {
            (Some(url), None) if trusted_image_url(&url) => {
                prepared.push(PreparedImage::Existing(url))
            }
            (None, Some(encoded)) => {
                if encoded.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
                    return Err(invalid("Catalog JPEG uploads may total at most 5 MiB"));
                }
                let bytes = STANDARD
                    .decode(encoded)
                    .map_err(|_| invalid("Invalid Base64 catalog JPEG"))?;
                validate_profile_jpeg(&bytes)?;
                total += bytes.len();
                if total > MAX_IMAGE_BYTES {
                    return Err(invalid("Catalog JPEG uploads may total at most 5 MiB"));
                }
                prepared.push(PreparedImage::Jpeg(bytes));
            }
            _ => {
                return Err(invalid(
                    "Each catalog image must be a WhatsApp HTTPS image URL or a JPEG upload",
                ));
            }
        }
    }
    Ok((input, prepared))
}

fn valid_product_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("Invalid WhatsApp catalog product ID"));
    }
    Ok(())
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
fn boolean(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| match value.as_str()? {
        "true" | "ISHIDDEN_TRUE" => Some(true),
        "false" | "ISHIDDEN_FALSE" => Some(false),
        _ => None,
    })
}
fn amount(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

fn has_data(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Array(items) => items.iter().any(has_data),
        Value::Object(fields) => fields.values().any(has_data),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

fn decode_product(product: &Value) -> Result<CatalogProduct> {
    let id = text(product, "id")
        .ok_or_else(|| unavailable("WhatsApp catalog response is missing the product ID"))?;
    valid_product_id(&id)?;
    let images = product.pointer("/media/images").and_then(Value::as_array);
    let image_urls: Vec<_> = images
        .into_iter()
        .flatten()
        .filter_map(|image| text(image, "original_image_url").filter(|url| trusted_image_url(url)))
        .collect();
    let image_url = images.into_iter().flatten().find_map(|image| {
        text(image, "request_image_url")
            .filter(|url| trusted_image_url(url))
            .or_else(|| text(image, "original_image_url").filter(|url| trusted_image_url(url)))
    });
    let videos = product.pointer("/media/videos");
    let has_video = videos.is_some_and(|value| {
        !value.is_null() && value.as_array().is_none_or(|items| !items.is_empty())
    });
    let images_complete =
        images.is_some_and(|items| !items.is_empty() && items.len() == image_urls.len());
    let unsupported_details = ["sale_price", "variant_info"]
        .iter()
        .any(|field| product.get(field).is_some_and(has_data))
        || product
            .pointer("/compliance_info/importer_name")
            .is_some_and(has_data)
        || product
            .pointer("/compliance_info/importer_address")
            .is_some_and(has_data);
    let price_amount_1000 = product.get("price").and_then(amount);
    if product.get("price").is_some_and(has_data) && price_amount_1000.is_none() {
        return Err(unavailable("WhatsApp catalog price was not recognized"));
    }
    Ok(CatalogProduct {
        id,
        name: text(product, "name"),
        description: text(product, "description"),
        retailer_id: text(product, "retailer_id"),
        price_amount_1000,
        currency: text(product, "currency"),
        image_url,
        image_urls,
        images_complete,
        has_video,
        unsupported_details,
        url: text(product, "url"),
        country_code_origin: product
            .pointer("/compliance_info/country_code_origin")
            .and_then(Value::as_str)
            .map(str::to_owned),
        origin_exempt: text(product, "compliance_category").as_deref()
            == Some("COUNTRY_ORIGIN_EXEMPT"),
        is_hidden: product.get("is_hidden").and_then(boolean),
        availability: text(product, "product_availability"),
        review_status: product
            .pointer("/status_info/status")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn catalog_variables(owner: &str, after: Option<&str>, limit: u32) -> Value {
    let mut product = json!({"jid": owner,"allow_shop_source":"ALLOWSHOPSOURCE_TRUE","width":"100","height":"100","limit":limit.to_string()});
    if let Some(after) = after {
        product["after"] = json!(after);
    }
    json!({"request":{"product_catalog":product}})
}

pub(crate) async fn read_catalog_mex(
    scope: &CatalogScope,
    after: Option<&str>,
    limit: u32,
) -> Result<CatalogPage> {
    scope.verify()?;
    let request = whatsapp_rust::mex_operation!(query_catalog).raw_request(catalog_variables(
        &scope.owner.to_non_ad_string(),
        after,
        limit,
    ));
    let response = scope
        .client
        .mex()
        .execute(request)
        .await
        .map_err(|_| unavailable("WhatsApp linked-device catalog query is unavailable"))?;
    scope.verify()?;
    if response
        .errors
        .as_ref()
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err(unavailable(
            "WhatsApp returned incomplete catalog information",
        ));
    }
    decode_catalog_page(
        response
            .data
            .as_ref()
            .ok_or_else(|| unavailable("WhatsApp catalog returned no data"))?,
    )
}

fn decode_catalog_page(data: &Value) -> Result<CatalogPage> {
    let catalog = data
        .pointer("/xwa_product_catalog_get_product_catalog/product_catalog")
        .ok_or_else(|| unavailable("WhatsApp catalog response was not recognized"))?;
    let products = catalog
        .get("products")
        .and_then(Value::as_array)
        .ok_or_else(|| unavailable("WhatsApp catalog response did not contain products"))?;
    let products = products
        .iter()
        .map(decode_product)
        .collect::<Result<Vec<_>>>()?;
    Ok(CatalogPage {
        products,
        after_cursor: catalog
            .pointer("/paging/after")
            .and_then(Value::as_str)
            .map(str::to_owned),
        before_cursor: catalog
            .pointer("/paging/before")
            .and_then(Value::as_str)
            .map(str::to_owned),
        source: "linked_catalog",
        product_writes_supported: true,
        collection_writes_supported: false,
    })
}

async fn read_product(scope: &CatalogScope, product: &str) -> Result<CatalogProduct> {
    scope.verify()?;
    let variables = json!({"request":{"product":{"jid":scope.owner.to_non_ad_string(),"product_id":product,"height":"100","width":"100","fetch_compliance_info":"true","variant_info_fields":"listing_details,types,availability,variant_properties","variant_thumbnail_height":"100","variant_thumbnail_width":"100"}}});
    let request = whatsapp_rust::mex_operation!(query_catalog_product).raw_request(variables);
    let response = scope
        .client
        .mex()
        .execute(request)
        .await
        .map_err(|_| unavailable("Could not read the product's current settings safely"))?;
    scope.verify()?;
    if response
        .errors
        .as_ref()
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err(unavailable("WhatsApp returned incomplete product details"));
    }
    let value = response
        .data
        .as_ref()
        .and_then(|data| data.pointer("/xwa_product_catalog_get_product/product_catalog/product"))
        .ok_or_else(|| unavailable("Could not read the product's current settings safely"))?;
    let observed = decode_product(value)?;
    if value.get("belongs_to").is_some_and(|value| {
        value.as_bool() == Some(false)
            || matches!(value.as_str(), Some("BELONGSTO_FALSE" | "false"))
    }) {
        return Err(invalid("Product is not in the selected account's catalog"));
    }
    if observed.id != product {
        return Err(unavailable("WhatsApp returned a different catalog product"));
    }
    Ok(observed)
}

struct OwnerToken {
    token: String,
    actor: String,
}

async fn owner_token(scope: &CatalogScope) -> Result<OwnerToken> {
    scope.verify()?;
    let waiter = scope.client.wait_for_node(
        NodeFilter::tag("notification")
            .attr("type", "business")
            .attr("from", "s.whatsapp.net"),
    );
    match scope
        .client
        .execute(CatalogNonceRequestSpec)
        .await
        .map_err(|_| unavailable("WhatsApp could not request catalog authorization"))?
    {
        Some(CatalogNonceStatus::Success) => {}
        Some(CatalogNonceStatus::RecoveryRequired) => {
            return Err(unavailable(
                "WhatsApp requires catalog account recovery in the Business app",
            ));
        }
        _ => return Err(unavailable("WhatsApp declined catalog authorization")),
    }
    let push = tokio::time::timeout(Duration::from_secs(20), waiter)
        .await
        .map_err(|_| unavailable("WhatsApp catalog authorization timed out"))?
        .map_err(|_| unavailable("WhatsApp catalog authorization was interrupted"))?;
    let nonce = parse_catalog_nonce_notification(push.get())
        .ok_or_else(|| unavailable("WhatsApp catalog authorization response was incomplete"))?;
    scope.verify()?;
    let node = NodeBuilder::new("iq")
        .attr("to", "s.whatsapp.net")
        .attr("type", "get")
        .attr("xmlns", "fb:thrift_iq")
        .attr("smax_id", "104")
        .children([NodeBuilder::new("parameters")
            .children([NodeBuilder::new("code").string_content(nonce).build()])
            .build()])
        .build();
    let response = scope
        .client
        .send_iq_node(node, Some(Duration::from_secs(20)))
        .await
        .map_err(|_| unavailable("WhatsApp rejected the catalog authorization exchange"))?;
    scope.verify()?;
    let root = response.get();
    let token_node = root
        .get_optional_child("access_token")
        .ok_or_else(|| unavailable("WhatsApp catalog authorization was incomplete"))?;
    let token = token_node
        .content_str()
        .or_else(|| std::str::from_utf8(token_node.content_bytes()?).ok())
        .filter(|token| !token.trim().is_empty() && token.len() <= 16384)
        .ok_or_else(|| unavailable("WhatsApp catalog authorization was incomplete"))?
        .to_owned();
    let actor = root
        .get_optional_child("business_person")
        .and_then(|node| node.attrs().optional_string("id"))
        .filter(|id| !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| {
            unavailable("WhatsApp catalog authorization did not include a business identity")
        })?
        .into_owned();
    Ok(OwnerToken { token, actor })
}

/// Verify that the linked account receives owner credentials. No catalog write
/// is submitted; an accepted token exchange alone cannot prove write access.
pub async fn verify_catalog_authorization(
    manager: &TransportManager,
    id: &str,
) -> Result<CatalogAuthorization> {
    let scope = manager.begin_catalog(id).await?;
    let _token = owner_token(&scope).await?;
    Ok(CatalogAuthorization { authorized: true })
}

fn graph_body(token: &OwnerToken, doc: &str, mut input: Value) -> Value {
    input["actor_id"] = json!(token.actor);
    json!({"access_token":token.token,"doc_id":doc,"variables":{"input":input},"locale":"en_US"})
}

fn graph_result(status: u16, body: &[u8]) -> Result<Value> {
    if body.len() > 1024 * 1024 {
        return Err(uncertain());
    }
    if status == 401 || status == 403 {
        return Err(unavailable(
            "WhatsApp denied authorization to manage this catalog",
        ));
    }
    if !(200..300).contains(&status) {
        return Err(if status >= 500 {
            uncertain()
        } else {
            unavailable("WhatsApp rejected the catalog mutation")
        });
    }
    let data: Value = serde_json::from_slice(body).map_err(|_| uncertain())?;
    if data.get("error").is_some_and(|error| !error.is_null())
        || data
            .get("errors")
            .and_then(Value::as_array)
            .is_some_and(|errors| !errors.is_empty())
    {
        if data.get("data").is_some_and(has_data) {
            return Err(uncertain());
        }
        let auth_error = data.pointer("/error/code").and_then(amount) == Some(190)
            || data
                .get("errors")
                .and_then(Value::as_array)
                .is_some_and(|errors| {
                    errors
                        .iter()
                        .any(|error| error.get("code").and_then(amount) == Some(190))
                });
        return Err(if auth_error {
            unavailable("WhatsApp denied authorization to manage this catalog")
        } else {
            unavailable(
                "WhatsApp rejected the catalog mutation; check catalog eligibility and product fields",
            )
        });
    }
    data.get("data")
        .filter(|data| data.is_object())
        .cloned()
        .ok_or_else(uncertain)
}

async fn execute_mutation(scope: &CatalogScope, doc: &str, input: Value) -> Result<Value> {
    let token = owner_token(scope).await?;
    scope.verify()?;
    let request = HttpRequest::post(GRAPH_ENDPOINT)
        .with_header("Accept", "application/json")
        .with_header("Content-Type", "application/json")
        .with_header("Origin", "https://web.whatsapp.com")
        .with_header("Referer", "https://web.whatsapp.com/")
        .with_body(graph_body(&token, doc, input).to_string());
    let mut request = request;
    if let Some(device) = scope
        .client
        .pn()
        .map(|jid| jid.device)
        .filter(|device| *device > 0)
    {
        request = request.with_header("X-WA-Device-ID", device.to_string());
    }
    // The SDK's HttpClient contract forbids following redirects. Avoid retries:
    // a failure after sending can have committed the product remotely.
    let response = scope
        .client
        .http_client()
        .execute(request)
        .await
        .map_err(|_| uncertain())?;
    if scope.verify().is_err() {
        return Err(uncertain());
    }
    graph_result(response.status_code, &response.body)
}

async fn upload_images(scope: &CatalogScope, images: Vec<PreparedImage>) -> Result<Vec<String>> {
    let mut urls = Vec::new();
    for image in images {
        scope.verify()?;
        let url = match image {
            PreparedImage::Existing(url) => url,
            PreparedImage::Jpeg(data) => {
                // Catalog product pictures are plaintext SHA-256-addressed uploads.
                // The SDK's generic Client::upload encrypts even this media type.
                let conn = scope.client.refresh_media_conn(false).await.map_err(|_| {
                    unavailable("WhatsApp could not authorize the catalog image upload")
                })?;
                let host = conn
                    .hosts
                    .iter()
                    .find(|host| trusted_media_host(&host.hostname))
                    .ok_or_else(|| {
                        unavailable("WhatsApp did not provide a trusted catalog image upload host")
                    })?;
                let url = raw_upload_url(&host.hostname, &conn.auth, &data)?;
                scope.verify()?;
                let request = HttpRequest::post(url)
                    .with_header("Origin", "https://web.whatsapp.com")
                    .with_header("Content-Type", "application/octet-stream")
                    .with_body(data);
                let response = scope
                    .client
                    .http_client()
                    .execute(request)
                    .await
                    .map_err(|_| unavailable("WhatsApp could not upload the catalog image"))?;
                if !(200..300).contains(&response.status_code) {
                    return Err(unavailable("WhatsApp rejected the catalog image upload"));
                }
                decode_raw_upload(&response.body)?
            }
        };
        urls.push(url);
    }
    Ok(urls)
}

fn product_info(input: &CatalogProductInput, urls: &[String], create: bool) -> Value {
    let mut info = json!({"name":input.name,"media":{"image":urls.iter().map(|url| json!({"url":url})).collect::<Vec<_>>()}});
    for (key, value) in [
        ("description", &input.description),
        ("url", &input.url),
        ("retailer_id", &input.retailer_id),
    ] {
        if let Some(value) = value {
            info[key] = json!(value);
        }
    }
    if let Some(hidden) = input.is_hidden.or(create.then_some(false)) {
        info["is_hidden"] = json!(hidden);
    }
    if let (Some(price), Some(currency)) = (input.price_amount_1000, &input.currency) {
        info["price"] = json!(price.to_string());
        info["currency"] = json!(currency);
    }
    if let Some(origin) = &input.country_code_origin {
        info["compliance_info"] = json!({"country_code_origin":origin});
    } else if input.origin_exempt == Some(true) {
        info["compliance_category"] = json!("COUNTRY_ORIGIN_EXEMPT");
    }
    info
}

fn product_mutation_input(scope: &CatalogScope, product: Option<&str>, info: Value) -> Value {
    let mut data = json!({"biz_jid":scope.owner.to_non_ad_string(),"width":100,"height":100,"product_info":info});
    if let Some(product) = product {
        data["product_id"] = json!(product);
    }
    json!({"product":data})
}

fn preserve_fields(input: &mut CatalogProductInput, observed: &CatalogProduct) -> Result<()> {
    if !observed.images_complete || observed.has_video || observed.unsupported_details {
        return Err(invalid(
            "This product has incomplete images or media/detail types RustWA cannot safely edit",
        ));
    }
    if input.description.is_none() {
        input.description = observed.description.clone();
    }
    if input.retailer_id.is_none() {
        input.retailer_id = observed.retailer_id.clone();
    }
    if input.url.is_none() {
        input.url = observed.url.clone();
    }
    if input.price_amount_1000.is_none() {
        input.price_amount_1000 = observed.price_amount_1000;
        input.currency = observed.currency.clone();
    }
    if input.price_amount_1000.is_some() != input.currency.is_some() {
        return Err(invalid(
            "The product's existing price or currency is incomplete",
        ));
    }
    if input.is_hidden.is_none() {
        input.is_hidden = observed.is_hidden;
    }
    if input.country_code_origin.is_none() && input.origin_exempt != Some(true) {
        input.country_code_origin = observed.country_code_origin.clone();
        if input.country_code_origin.is_none()
            && observed.origin_exempt
            && input.origin_exempt.is_none()
        {
            input.origin_exempt = Some(true);
        }
    }
    if input.country_code_origin.is_none() && input.origin_exempt != Some(true) {
        return Err(invalid(
            "Specify the country of origin before editing this product",
        ));
    }
    Ok(())
}

pub async fn create_catalog_product(
    manager: &TransportManager,
    id: &str,
    input: CatalogProductInput,
) -> Result<CatalogProduct> {
    let (input, images) = normalize_fields(input)?;
    if input.country_code_origin.is_none() && input.origin_exempt != Some(true) {
        return Err(invalid(
            "Specify the catalog product's country of origin or explicit exemption",
        ));
    }
    if images
        .iter()
        .any(|image| matches!(image, PreparedImage::Existing(_)))
    {
        return Err(invalid(
            "For a new catalog product, upload JPEG images from your device",
        ));
    }
    let scope = manager.begin_catalog(id).await?;
    let urls = upload_images(&scope, images).await?;
    let data = execute_mutation(
        &scope,
        ADD_PRODUCT_DOC,
        product_mutation_input(&scope, None, product_info(&input, &urls, true)),
    )
    .await?;
    decode_product(
        data.pointer("/xfb_whatsapp_catalog_add_product/product")
            .ok_or_else(uncertain)?,
    )
    .map_err(|_| uncertain())
}

pub async fn update_catalog_product(
    manager: &TransportManager,
    id: &str,
    product: &str,
    input: CatalogProductInput,
) -> Result<CatalogProduct> {
    valid_product_id(product)?;
    let clearing = [
        input
            .description
            .as_deref()
            .is_some_and(|value| value.trim().is_empty()),
        input
            .retailer_id
            .as_deref()
            .is_some_and(|value| value.trim().is_empty()),
        input
            .url
            .as_deref()
            .is_some_and(|value| value.trim().is_empty()),
    ];
    let (mut input, images) = normalize_fields(input)?;
    let scope = manager.begin_catalog(id).await?;
    let existing = read_product(&scope, product).await?;
    if clearing
        .into_iter()
        .zip([&existing.description, &existing.retailer_id, &existing.url])
        .any(|(clear, value)| clear && value.is_some())
    {
        return Err(invalid(
            "Clearing existing optional catalog text is not verified; omit it to retain the saved value",
        ));
    }
    preserve_fields(&mut input, &existing)?;
    if images.iter().any(
        |image| matches!(image, PreparedImage::Existing(url) if !existing.image_urls.contains(url)),
    ) {
        return Err(invalid(
            "Only existing original image URLs from this product may be retained",
        ));
    }
    let urls = upload_images(&scope, images).await?;
    let data = execute_mutation(
        &scope,
        EDIT_PRODUCT_DOC,
        product_mutation_input(&scope, Some(product), product_info(&input, &urls, false)),
    )
    .await?;
    let updated = decode_product(
        data.pointer("/xfb_whatsapp_catalog_edit_product/product")
            .ok_or_else(uncertain)?,
    )
    .map_err(|_| uncertain())?;
    if updated.id != product {
        return Err(uncertain());
    }
    Ok(updated)
}

pub async fn delete_catalog_product(
    manager: &TransportManager,
    id: &str,
    product: &str,
) -> Result<CatalogDeleteResult> {
    valid_product_id(product)?;
    let scope = manager.begin_catalog(id).await?;
    let result = execute_mutation(
        &scope,
        DELETE_PRODUCT_DOC,
        json!({"biz_jid":scope.owner.to_non_ad_string(),"product_ids":[product]}),
    )
    .await?;
    if result
        .pointer("/xfb_whatsapp_catalog_delete_product/deleted_count")
        .and_then(Value::as_u64)
        != Some(1)
    {
        return Err(uncertain());
    }
    Ok(CatalogDeleteResult {
        status: "ok".into(),
        deleted: 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_input() -> CatalogProductInput {
        CatalogProductInput {
            name: "Sample product".into(),
            description: None,
            retailer_id: None,
            url: None,
            price_amount_1000: Some(2500),
            currency: Some("USD".into()),
            is_hidden: Some(true),
            country_code_origin: Some("US".into()),
            origin_exempt: None,
            images: vec![CatalogImageInput {
                url: None,
                jpeg_base64: Some(STANDARD.encode([0xff, 0xd8, 1, 2, 0xff, 0xd9])),
            }],
        }
    }

    #[test]
    fn raw_catalog_upload_uses_plaintext_hash_and_validates_receipt() {
        let expected_hash = "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0";
        let url = raw_upload_url("mmg.whatsapp.net", "a+b/", b"abc").unwrap();
        assert_eq!(
            url,
            format!(
                "https://mmg.whatsapp.net/product/image/{expected_hash}?auth=a%2Bb%2F&token={expected_hash}"
            )
        );
        assert!(raw_upload_url("evil.example", "value", b"abc").is_err());
        assert!(raw_upload_url("a.whatsapp.net", "value", b"abc").is_err());
        assert!(raw_upload_url("mmg.whatsapp.net:443", "value", b"abc").is_err());
        assert_eq!(
            decode_raw_upload(br#"{"direct_path":"/product/image/sample"}"#).unwrap(),
            "https://mmg.whatsapp.net/product/image/sample"
        );
        assert!(decode_raw_upload(br#"{"direct_path":"//example.com/test"}"#).is_err());
        assert!(!trusted_image_url(
            "https://mmg.whatsapp.net@evil.example/a"
        ));
    }

    #[test]
    fn product_payload_is_validated_and_owner_errors_do_not_leak_secrets() {
        let (input, images) = normalize_fields(fixture_input()).unwrap();
        assert_eq!(images.len(), 1);
        let info = product_info(&input, &["https://mmg.whatsapp.net/example".into()], true);
        assert_eq!(info["price"], "2500");
        assert_eq!(info["currency"], "USD");
        assert_eq!(
            info["media"]["image"][0]["url"],
            "https://mmg.whatsapp.net/example"
        );
        assert_eq!(info["compliance_info"]["country_code_origin"], "US");
        let token = OwnerToken {
            token: "fixture-secret".into(),
            actor: "12345".into(),
        };
        let body = graph_body(
            &token,
            ADD_PRODUCT_DOC,
            json!({"product":{"product_info":info}}),
        );
        assert_eq!(body["variables"]["input"]["actor_id"], "12345");
        assert_eq!(body["doc_id"], ADD_PRODUCT_DOC);
        let error = graph_result(
            200,
            br#"{"errors":[{"code":190,"message":"fixture-secret"}]}"#,
        )
        .unwrap_err();
        assert!(!error.to_string().contains("fixture-secret"));
        assert!(
            graph_result(500, b"no response")
                .unwrap_err()
                .to_string()
                .contains("unconfirmed")
        );
        let mut invalid_input = fixture_input();
        invalid_input.currency = None;
        assert!(normalize_fields(invalid_input).is_err());
        let mut invalid_origin = fixture_input();
        invalid_origin.origin_exempt = Some(true);
        assert!(normalize_fields(invalid_origin).is_err());
    }

    #[test]
    fn catalog_read_retains_every_original_and_rejects_unsupported_edit() {
        let page=decode_catalog_page(&json!({"xwa_product_catalog_get_product_catalog":{"product_catalog":{"products":[{
            "id":"123", "name":"Item", "currency":"USD", "price":"2500", "is_hidden":"ISHIDDEN_TRUE",
            "description":"Existing description", "compliance_info":{"country_code_origin":"US"},
            "media":{"images":[{"request_image_url":"https://mmg.whatsapp.net/thumb","original_image_url":"https://mmg.whatsapp.net/a"},{"original_image_url":"https://scontent.fbcdn.net/b"}],"videos":[]}
        }],"paging":{"after":"cursor"}}}})).unwrap();
        assert_eq!(
            page.products[0].image_urls,
            vec!["https://mmg.whatsapp.net/a", "https://scontent.fbcdn.net/b"]
        );
        let mut observed = page.products[0].clone();
        assert!(observed.images_complete);
        let mut input = fixture_input();
        input.country_code_origin = None;
        input.price_amount_1000 = None;
        input.currency = None;
        preserve_fields(&mut input, &observed).unwrap();
        assert_eq!(input.description.as_deref(), Some("Existing description"));
        assert_eq!(input.country_code_origin.as_deref(), Some("US"));
        assert_eq!(input.price_amount_1000, Some(2500));
        observed.has_video = true;
        assert!(preserve_fields(&mut input, &observed).is_err());
        assert!(
            decode_catalog_page(
                &json!({"xwa_product_catalog_get_product_catalog":{"product_catalog":{}}})
            )
            .is_err()
        );
    }
}
