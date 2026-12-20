# RustWA agent instructions

- Use subagents proactively whenever independent implementation, debugging, research, design, testing or review tasks can run in parallel. Assign bounded ownership, continue independent work in the main conversation, integrate results, and verify independently.
- Keep the REST API, MCP tools and browser client aligned. Implement real supported WhatsApp SDK capabilities, validate inputs and report unavailable or unverified operations clearly.
- Preserve linked session identities, private account data and message history. Keep session credentials and pairing codes outside source control and logs.
- Verify desktop and mobile frontend flows, build and test the Rust backend, and verify the exact commit and deployment before calling a release shipped.
