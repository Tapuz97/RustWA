# RustWA capability matrix

RustWA is building a linked-device operator console with the same account operations exposed through REST, MCP and the browser. The reference surface is WhatsApp Web and its Business features. SDK support is versioned independently of the RustWA application.

## Current expansion

| Area | RustWA capability | Status |
| --- | --- | --- |
| Deployment | Instance name, advertised browser URL, preferred native loopback listener, effective bind address and private MCP URL | Implemented |
| Linked accounts | Persistent sessions, QR/code pairing, local display names, connect/disconnect | Implemented |
| Own profile | Read profile, change display name, About and JPEG profile photo | Implemented |
| Business profile | Read and update supported profile fields and opening hours | Implemented |
| Business catalog | Paginated catalog products and collections | Implemented, read access |
| Business labels and lists | Read sync state, create/update/delete editable labels and custom lists, assign/unassign chats | Implemented |
| Chat controls | Archive, pin, mute, mark read/unread and corresponding reverse actions | Implemented |
| Contact information | Known direct-chat addresses, explicit contact lookup and profile avatars where available | Implemented |
| Privacy | Read category/value settings and set supported typed values | Implemented |
| Groups | List, create, metadata, participant administration, subject/description, leave and invite links | Implemented |
| Text messages | Message sending, recording incoming messages and receipts, and verified PN/LID chat-identity reconciliation | Implemented |

Account mutations change the actual WhatsApp account. The browser requests explicit confirmation for sensitive destructive operations. Agent operators must check the target session and obtain the account owner's authorization.

The deployment URL is an advertised address. DNS, TLS, Docker port publishing and proxy authentication are managed by the deployment host. A preferred loopback listener can be saved for a native deployment and takes effect after restart. An explicit deployment environment override controls container binding. The local account display name is keyed by the immutable session ID, so rename preserves linked-device credentials and journal history.

## Next feature groups

The pinned WhatsApp SDK provides a protocol foundation for these additional RustWA capabilities. Each requires a tested API, UI and storage implementation before it is exposed.

- Media handling (images, video, audio, documents, stickers), with bounded uploads and private downloads.
- Message actions (reply, forward, edit, react, revoke, star, send read receipts), and message-search/history improvements.
- Remaining contact and account controls (save/remove contacts, blocklist, additional privacy exceptions, disappearing messages and linked-device management).
- Group administration refinements (approval, announcement and lock settings, join requests, participation and invite workflows).
- Polls, status, channels/newsletters, Business quick replies, chat assignment and notes.
- Event webhooks, automation schedules, and integration diagnostics.
- Optional calls with a separately implemented audio/video transport and browser media controls.

## Transport limits

The current upstream linked-device SDK exposes business catalog retrieval but does not expose verified product create/update/delete operations. The full phone address book and phone-only account registration/identity settings are outside the current gateway surface. The SDK and WhatsApp server can impose synchronization and account-specific restrictions on lists, history and operations. RustWA does not fabricate unavailable account state.

Sources: [WhatsApp linked devices](https://faq.whatsapp.com/378279804439436/), [WhatsApp Business Web profile](https://faq.whatsapp.com/665179381840568/?cms_platform=web), [whatsapp-rust v0.9.0](https://github.com/oxidezap/whatsapp-rust/tree/v0.9.0).
