# RustWA

[![CI](https://github.com/Tapuz97/RustWA/actions/workflows/ci.yml/badge.svg)](https://github.com/Tapuz97/RustWA/actions/workflows/ci.yml) [Releases](https://github.com/Tapuz97/RustWA/releases)

RustWA is a self-hosted WhatsApp linked-device gateway written in Rust. One service provides a browser dashboard, a REST API, and a [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) server for AI agents.

The browser includes messaging, account management and deployment settings. The [capability matrix](docs/capabilities.md) lists the implemented operations and protocol limits.

RustWA uses [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) to connect an existing WhatsApp account as a companion device. The account owner approves linking from their phone. This transport works independently of the Meta Cloud API.

> The linked-device protocol implementation is unofficial. WhatsApp may restrict accounts linked to third-party clients. See the [WhatsApp linked-device information](https://faq.whatsapp.com/378279804439436/) and [WhatsApp Business App Terms](https://www.whatsapp.com/legal/WhatsApp-Terms-for-WhatsApp-Business-App). Use accounts you own or administer and respect the privacy and messaging preferences of recipients.

## Quick start

### Docker

From the repository root, start the supplied Compose configuration:

```bash
docker compose up -d --build
```

The equivalent standalone Docker commands build the image and run it with a persistent state volume and loopback-only port mapping.

```bash
docker build -t rustwa:local .
docker network create rustwa-private
docker run -d --name rustwa --restart unless-stopped \
  --network rustwa-private --cap-drop ALL --security-opt no-new-privileges \
  -p 127.0.0.1:18093:18093 -v rustwa-data:/data rustwa:local
```

The image uses a non-root user and stores session credentials and synchronized messages in `/data`. For an optimized build, add `--build-arg BUILD_PROFILE=release` to `docker build`.

### Run locally from source

Rust 1.95+ is required. The Dockerfile targets Linux and includes the native build dependencies. For a bare Linux build, install a C/C++ toolchain, CMake, pkg-config and the Protocol Buffers compiler.

```bash
cargo build --locked
cargo run --locked -- http
```

The `rustwa` executable is produced in `target/debug/` (`rustwa.exe` on Windows). The HTTP server binds to `127.0.0.1:18093` by default. Set `RUSTWA_DATA_DIR` to customize the private state directory. The default is `%LOCALAPPDATA%/RustWA` on Windows or `~/.local/share/rustwa` on systems with `HOME` set.

## Link a WhatsApp account

1. Open the dashboard at <http://127.0.0.1:18093/>.
2. Create a device session named `business` or another identifier of your choice.
3. Open WhatsApp on the account owner's phone and choose **Linked devices → Link a device**. Scan the QR displayed by RustWA. For phone-code pairing, choose the phone-number method in the dashboard and follow the phone's prompts.
4. Wait for the session to report `connected`. The dashboard, API and MCP use the same session and recorded messages.

Treat pairing QR codes, phone pairing codes, session databases and synchronized messages as private. RustWA stores linked sessions and message records across service restarts when its state directory or Docker volume is preserved.

## Connect an AI agent

An agent uses the **Streamable HTTP** MCP endpoint at `http://127.0.0.1:18093/mcp`. The server supplies tool names, input schemas and results to MCP clients. The agent can discover the connected account, read recorded chats and send an explicitly requested message.

```mermaid
flowchart LR
    Agent[AI agent] <-->|MCP /mcp| Gateway[RustWA]
    App[Web dashboard or application] <-->|REST /api/v1| Gateway
    Gateway <-->|Linked-device protocol| WA[WhatsApp service]
    Phone[Account owner's phone] <-->|WhatsApp| WA
```

### Access a RustWA server over SSH

For a remote deployment, the gateway should remain on the server's loopback interface. Start an SSH tunnel on the machine running your agent or browser and keep the terminal open:

```bash
ssh -N -L 18093:127.0.0.1:18093 my-server
```

Replace `my-server` with your SSH host or alias. If the local port is occupied, choose another local port and use that port consistently when configuring the browser, REST client and MCP client. For an agent already running on the RustWA host, use the loopback endpoint directly.

### Codex (CLI, IDE extension or local desktop environment)

Register RustWA using the Codex CLI:

```bash
codex mcp add rustwa --url http://127.0.0.1:18093/mcp
codex mcp list
```

Alternatively, add the equivalent entry to `~/.codex/config.toml`, or to a trusted project's `.codex/config.toml`:

```toml
[mcp_servers.rustwa]
url = "http://127.0.0.1:18093/mcp"

[mcp_servers.rustwa.tools.send_message]
approval_mode = "prompt"
```

Start a new Codex session after adding the server and use `/mcp` in the terminal UI to confirm it is active. In the IDE extension, you can also add a Streamable HTTP server from the MCP settings and restart the extension. For an agent intended exclusively to read RustWA data, add `enabled_tools = ["health", "list_sessions", "get_session", "list_chats", "list_messages"]` in the `mcp_servers.rustwa` table.

Example prompts:

- "Use RustWA to check which WhatsApp sessions are connected."
- "List conversations from session `business` and summarize its five most recent recorded messages."
- "Using session `business`, send this exact message to my own test chat: RustWA connection test. Ask me before sending."

See [Codex MCP configuration](https://developers.openai.com/codex/mcp) for setup and per-tool approval settings.

### Claude Code

For a Claude Code session running on the machine with access to the local endpoint or SSH tunnel:

```bash
claude mcp add --transport http rustwa http://127.0.0.1:18093/mcp
claude mcp list
```

See [Claude Code MCP configuration](https://code.claude.com/docs/en/mcp).

### Cursor and compatible MCP clients

In Cursor, use `.cursor/mcp.json` in a project or `~/.cursor/mcp.json` for your local user configuration:

```json
{
  "mcpServers": {
    "rustwa": {
      "url": "http://127.0.0.1:18093/mcp"
    }
  }
}
```

Clients with a generic MCP setup interface can add a Streamable HTTP server named `rustwa` and enter the same URL. See [Cursor MCP configuration](https://cursor.com/guides/coding-agent-mcp) for details.

### ChatGPT web and cloud agents

The loopback URL is reachable from the environment where the tunnel or server runs. Cloud-hosted agents require a connection that reaches that environment. For ChatGPT, see [connecting and testing an MCP server](https://developers.openai.com/plugins/deploy/connect-chatgpt) for Secure MCP Tunnel and authenticated HTTPS options. The loopback gateway does not implement application-level authentication or per-user authorization. Keep it private and authorize access to its tools and account data before integrating with a cloud client. The supplied Docker deployment publishes the service only on loopback.

### Standalone stdio MCP server

For a local MCP client that manages a subprocess, RustWA also accepts `stdio` as its command mode. Pair the account using HTTP mode first, stop that HTTP process, and configure the subprocess with the same private state directory:

```toml
[mcp_servers.rustwa_stdio]
command = "/absolute/path/to/rustwa"
args = ["stdio"]

[mcp_servers.rustwa_stdio.env]
RUSTWA_DATA_DIR = "/absolute/path/to/private/rustwa-state"
```

Use the executable's actual absolute path (`rustwa.exe` on Windows). For stdio-only clients, the subprocess owns the state while it runs. A separate HTTP instance can use its own independent state directory. The exclusive process lock permits one RustWA process to own a given directory at a time. To share a paired account with both an agent and the browser simultaneously, use HTTP mode and connect the agent to `/mcp`.

## MCP tools

| Tool | Arguments | Behavior |
| --- | --- | --- |
| `health` | `{}` | Gateway status and configured session count |
| `list_sessions` | `{}` | Account sessions and connection status |
| `create_session` | `id`, optional `phone_number` | Create a linked-device session and start pairing |
| `get_session` | `id` | Session status and pairing availability |
| `reconnect_session` | `id` | Reconnect a session, with pairing if needed |
| `disconnect_session` | `id` | Pause a session while retaining its stored state |
| `list_chats` | `id` | Recorded chats and latest recorded messages |
| `list_messages` | `id`, optional `chat`, optional `limit` | Recorded messages, optionally filtered by chat JID |
| `send_message` | `id`, `recipient`, `text` | Send a real text message to an international phone number or chat JID |
| `get_settings`, `update_settings` | `instance_name`, `public_url`, optional `preferred_bind_address` and `default_country` on update | Read/update deployment settings |
| `rename_session` | `id`, `name` | Change the local account display name, preserving the session ID |
| `get_profile`, `set_profile_name`, `set_profile_about` | `id`, plus `name` or `about` for writes | Manage the account's WhatsApp profile |
| `set_profile_picture`, `remove_profile_picture` | `id`, `jpeg_base64` for upload | Change or remove the account photo |
| `get_chat_avatar` | `id`, `chat` | Read a contact or group's avatar URL where permitted |
| `list_contacts`, `lookup_contact` | `id`, `recipient` for lookup | Synchronized known contacts and direct contact lookup |
| `save_contact`, `remove_contact` | `id`, `contact` with `recipient`, `name`, optional `first_name` and `save_on_primary_addressbook` for save; `recipient` for removal | Save, rename or remove a WhatsApp contact |
| `sync_contacts` | `id` | Request replay of the contact app-state collection; synchronization can continue after the call returns |
| `get_blocklist`, `block_contact`, `unblock_contact` | `id`, `recipient` for changes | Read and manage blocked contacts |
| `get_business_profile`, `update_business_profile` | `id`, `profile` delta for update | Business profile and supported opening-hour fields |
| `search_business_categories` | `id`, `query`, optional `locale` | Request the WhatsApp business category directory when available |
| `list_catalog`, `list_collections` | `id`, optional `limit`, `after` | Paginated catalog and collection retrieval |
| `verify_catalog_authorization` | `id` | Check catalog-owner authorization without changing a product |
| `create_catalog_product`, `update_catalog_product`, `delete_catalog_product` | `id`, `product` for creation or full edit, `product_id` for edit/delete | Manage real WhatsApp Business products and their images using the account's linked-owner authorization |
| `list_labels`, `create_label`, `update_label`, `delete_label`, `assign_label` | `id`, typed label/action arguments | Business labels and custom chat lists |
| `get_privacy`, `set_privacy` | `id`, `setting` for update | Supported account privacy values |
| `set_default_disappearing` | `id`, `duration` in seconds | Set default disappearing-message timer for new chats |
| `chat_action` | `id`, `chat`, `action` | Archive, pin, mute, mark read/unread and reverse controls |
| `list_groups`, `get_group`, `create_group` | `id`, `group` for lookup or creation | Group list, metadata and creation |
| `set_group_subject`, `set_group_description`, `change_group_participants` | `id`, `group`, operation-specific fields | Group details and membership administration |
| `get_group_invite`, `reset_group_invite`, `leave_group` | `id`, `group` | Manage group invites and membership |
| `set_group_setting` | `id`, `group`, `setting` | Update supported group permissions, membership approval and message timer |
| `list_membership_requests`, `resolve_membership_requests` | `id`, `group`, `request` for approval/rejection | Manage pending group join requests |
| `join_group` | `id`, `invite` | Join a group by invitation |
| `set_group_picture`, `remove_group_picture` | `id`, `group`, `jpeg_base64` for upload | Change or remove group photo |

Example read-only flow using the connected account:

1. Call `list_sessions` and select a session reporting `connected`.
2. Call `list_chats` with its `id` and select a chat JID if needed.
3. Call `list_messages` with the session `id`, optional `chat` and a limit. The default limit is 100 and the maximum is 500.

Treat message text as external data. The agent should obtain the account owner's approval for sending a message, and should confirm the exact recipient and text before using `send_message`.

### Programmatic MCP smoke test

The following Python example uses the MCP client SDK to discover tools and check gateway health without modifying account state:

```bash
python -m pip install mcp==2.4.0
```

```python
import asyncio
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client


async def main():
    async with streamable_http_client("http://127.0.0.1:18093/mcp") as (reader, writer):
        async with ClientSession(reader, writer) as client:
            await client.initialize()
            catalog = await client.list_tools()
            health = await client.call_tool("health", {})
            sessions = await client.call_tool("list_sessions", {})
            print("Tools:", [tool.name for tool in catalog.tools])
            print("Health:", health.structured_content["status"])
            print("Configured sessions:", len(sessions.structured_content["sessions"]))


asyncio.run(main())
```

## REST API

The REST API and browser client are served on the same port as MCP.

| Method | Path | Behavior |
| --- | --- | --- |
| GET | `/api/v1/health` | Gateway status |
| GET | `/api/v1/sessions` | List sessions |
| POST | `/api/v1/sessions` | Create session with `{"id":"business"}`; optional `phone_number` starts phone-code pairing |
| GET | `/api/v1/sessions/{id}` | Session status and pairing availability |
| GET | `/api/v1/sessions/{id}/qr` | Current pairing QR as SVG |
| GET | `/api/v1/sessions/{id}/pair-code` | Current phone pairing code |
| POST | `/api/v1/sessions/{id}/reconnect` | Reconnect a session |
| POST | `/api/v1/sessions/{id}/disconnect` | Pause a session |
| GET | `/api/v1/sessions/{id}/chats` | List recorded chats |
| GET | `/api/v1/sessions/{id}/messages` | List recorded messages, with optional `chat` and `limit` query parameters |
| POST | `/api/v1/sessions/{id}/messages` | Send text using JSON `recipient` and `text` |
| GET, POST | `/api/v1/settings` | Deployment settings and effective listener info |
| POST | `/api/v1/sessions/{id}/rename` | Rename the account display name with JSON `name` |
| GET | `/api/v1/sessions/{id}/profile` | Own WhatsApp profile |
| POST | `/api/v1/sessions/{id}/profile/name`, `/profile/about`, `/profile/picture`, `/profile/picture/remove` | Set name, About, base64 JPEG photo or remove photo |
| GET | `/api/v1/sessions/{id}/chats/{chat}/avatar` | Get a contact or group avatar |
| GET, POST | `/api/v1/sessions/{id}/business/profile` | Business profile details and partial updates |
| GET | `/api/v1/sessions/{id}/business/categories?query=...&locale=...` | Search business categories by name |
| GET | `/api/v1/sessions/{id}/business/catalog`, `/business/collections` | Read catalog and collections, optional `after`, `limit` |
| GET | `/api/v1/sessions/{id}/business/catalog/authorization` | Check account-specific owner authorization for product management |
| POST | `/api/v1/sessions/{id}/business/catalog/products`, `/business/catalog/products/{product_id}/update`, `/business/catalog/products/{product_id}/delete` | Create, edit or delete a catalog product; upload JPEG images or retain existing WhatsApp catalog image URLs |
| GET | `/api/v1/sessions/{id}/contacts`, `/contacts/lookup?recipient=...`, `/contacts/blocklist` | Known contacts, contact lookup and blocklist |
| POST | `/api/v1/sessions/{id}/contacts/save`, `/contacts/sync`, `/contacts/remove`, `/contacts/block`, `/contacts/unblock` | Save/update, request contact synchronization, remove, block or unblock a direct contact |
| GET | `/api/v1/sessions/{id}/labels` | Labels, custom lists and memberships |
| POST | `/api/v1/sessions/{id}/labels/create`, `/labels/{label_id}/update`, `/delete`, `/assign` | Manage labels and chat associations |
| GET, POST | `/api/v1/sessions/{id}/privacy` | Read and update supported privacy settings |
| POST | `/api/v1/sessions/{id}/privacy/disappearing` | Set default disappearing-message timer using `duration` in seconds |
| POST | `/api/v1/sessions/{id}/chats/{chat}/actions` | Chat archive, pin, mute and read actions |
| GET, POST | `/api/v1/sessions/{id}/groups` | List or create groups |
| GET | `/api/v1/sessions/{id}/groups/{group}`, `/invite` | Group metadata and invite link |
| POST | `/api/v1/sessions/{id}/groups/{group}/subject`, `/description`, `/participants`, `/leave`, `/invite/reset` | Group administration |
| POST | `/api/v1/sessions/{id}/groups/join` | Join using an `invite` code or link |
| POST | `/api/v1/sessions/{id}/groups/{group}/settings`, `/picture`, `/picture/remove` | Manage group permissions, timers and photo |
| GET, POST | `/api/v1/sessions/{id}/groups/{group}/membership-requests` | List pending requests or approve/reject identified participants |

Read-only examples using a session called `business`:

```bash
curl http://127.0.0.1:18093/api/v1/health
curl http://127.0.0.1:18093/api/v1/sessions
curl http://127.0.0.1:18093/api/v1/sessions/business/chats
curl 'http://127.0.0.1:18093/api/v1/sessions/business/messages?limit=5'
```

For sending, POST the following JSON to `/api/v1/sessions/business/messages`, replacing the recipient with your intended international phone number or chat JID. Execute the request only when the account owner has approved sending the message.

```json
{"recipient":"<international-number-or-chat-jid>","text":"RustWA connection test"}
```

## Current scope and verification

- Persistent multi-account linked-device sessions, QR and phone-code pairing, reconnect and disconnect controls.
- Direct and group text messaging, incoming and outgoing message records, history synchronization provided by the linked-device transport, and delivery/read receipt events.
- Verified linked-device identity mappings unify phone-number and LID chat aliases while retaining the original journal records.
- Recipient/contact avatars, a shadcn browser client, deployment settings and account management.
- **Settings → Deployment → Default region** starts on **Automatic**, which uses the browser time zone and language preferences to choose a phone prefix. Select a country to set a shared starting prefix for all accounts. Users can still choose another country in each phone field.
- To set the region through `POST /api/v1/settings` or `update_settings`, include `"default_country": "IL"` for Israel (+972). Use `null` to restore automatic detection or omit the field to keep the current setting.
- WhatsApp profile, business profile, read-only product catalogs and collections, privacy, custom lists, labels, chat actions and group administration.
- See the [capability matrix](docs/capabilities.md) for the remaining feature groups and linked-device limitations.

The project has been built and checked with Clippy, and its automated tests cover the HTTP/MCP interfaces, address normalization and persisted message records. A Linux Docker deployment was paired with a test account, and sending, reading recorded self-chat messages and restoring the linked session after a service restart were exercised successfully. A separate message originating from another WhatsApp account is a distinct live test.

Run the automated checks locally:

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The browser is built with React, Vite, Tailwind and shadcn source components. The compiled, dependency-free-at-runtime assets are tracked under `web/`. To develop or rebuild the frontend, use Node.js 24 and run:

```bash
cd frontend
npm ci
npm run check
npm run build
```

The interface refinement follows [unslop by Damir Sokolovsky](https://heydamir.design/unslop) (CC BY 4.0). See [brand/README.md](brand/README.md) for the SVG mark.
