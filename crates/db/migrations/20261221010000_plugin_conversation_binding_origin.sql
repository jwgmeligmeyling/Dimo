-- Record why a plugin may use a Conversation. `created`: the plugin created it
-- (kept across disable/uninstall, like the Conversation itself). `mcp_session`:
-- the Host delivered the plugin's conversation-scoped MCP server into that
-- Conversation's Agent session; revoked when the plugin is disabled or uninstalled.
ALTER TABLE plugin_conversation_bindings
    ADD COLUMN origin TEXT NOT NULL DEFAULT 'created';
