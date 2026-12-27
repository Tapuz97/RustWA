# RustWA capability matrix

RustWA is building a linked-device operator console with the same account operations exposed through REST, MCP and the browser. The reference surface is WhatsApp Web and its Business features. SDK support is versioned independently of the RustWA application.

## Current expansion

| Area | RustWA capability | Status |
| --- | --- | --- |
| Deployment | Instance name, advertised browser URL, preferred native loopback listener, effective bind address and private MCP URL | Implemented |
| Linked accounts | Persistent sessions, QR/code pairing, local display names, connect/disconnect | Implemented |
| Own profile | Read push name and available business name, change push name, About and JPEG profile photo. Edit the business name in WhatsApp Business on the primary phone. | Implemented |
| Business profile | Read and update supported profile fields and opening hours, search business categories when available, or supply verified category IDs | Implemented |
| Business catalog | Paginated product and collection retrieval, create/edit/delete products, JPEG product images | Product operations implemented; collections read access |
| Business labels and lists | Read sync state, create/update/delete editable labels and custom lists, assign/unassign chats | Implemented |
| Chat controls | Archive, pin, mute, mark read/unread and corresponding reverse actions | Implemented |
| Contacts | Recorded direct-chat addresses and synchronized saved contacts, lookup, save/rename, remove, explicit synchronization request, block/unblock, blocklist, and profile avatars where available | Implemented |
| Privacy | Read category/value settings, set supported typed values, set default disappearing-message timer for new chats | Implemented |
| Groups | List, create, join by invitation, metadata, participant administration, subject/description, photo, group settings and permissions, disappearing messages, join-request approval/rejection, leave and invite links | Implemented |
| Text messages | Message sending, recording incoming messages and receipts, and verified PN/LID chat-identity reconciliation | Implemented |

Account mutations change the actual WhatsApp account. The browser requests explicit confirmation for sensitive destructive operations. Agent operators must check the target session and obtain the account owner's authorization.

The deployment URL is an advertised address. DNS, TLS, Docker port publishing and proxy authentication are managed by the deployment host. A preferred loopback listener can be saved for a native deployment and takes effect after restart. An explicit deployment environment override controls container binding. The local account display name is keyed by the immutable session ID, so rename preserves linked-device credentials and journal history.

## Next feature groups

The pinned WhatsApp SDK provides a protocol foundation for these additional RustWA capabilities. Each requires a tested API, UI and storage implementation before it is exposed.

- Media handling (images, video, audio, documents, stickers), with bounded uploads and private downloads.
- Message actions (reply, forward, edit, react, revoke, star, send read receipts), and message-search/history improvements.
- Remaining account controls, including privacy exclusion-list editing and linked-device management.
- Polls, status, channels/newsletters, Business quick replies, chat assignment and notes.
- Event webhooks, automation schedules, and integration diagnostics.
- Optional calls with a separately implemented audio/video transport and browser media controls.

## Transport limits

RustWA uses the selected linked account's own catalog authorization for current GraphQL product operations, alongside catalog retrieval through the linked-device SDK. The older catalog mutation protocol has been replaced by this owner-authenticated flow ([Baileys protocol implementation](https://github.com/WhiskeySockets/Baileys/blob/master/packages/baileys/src/Socket/business-graphql.ts)). Catalog collections currently support retrieval. Video product media, incomplete image data and account-specific GraphQL permission failures can limit product editing. RustWA's contact list combines recorded chat addresses with contacts whose app-state events or confirmed SDK writes it has observed. A pre-existing saved contact can remain unknown until synchronization, and the full phone address book is outside the current gateway surface. The SDK does not expose the current default disappearing-message timer or the data needed to edit privacy exclusion lists. WhatsApp can impose account-specific permissions and synchronization restrictions on operations.

Sources: [WhatsApp linked devices](https://faq.whatsapp.com/378279804439436/), [WhatsApp Business Web profile](https://faq.whatsapp.com/665179381840568/?cms_platform=web), [whatsapp-rust v0.9.0](https://github.com/oxidezap/whatsapp-rust/tree/v0.9.0).
