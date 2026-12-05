# Separate ChatGPT Sidebar History

When an account has access to local or cloud Work, the upstream ChatGPT
product sidebar shows **All** history: ChatGPT conversations and Codex tasks
together. Business workspaces with Work enabled can therefore show the same
local tasks and projects in both product modes. Consumer accounts can appear
different because their Work availability also depends on rollout rules.
Current upstream builds no longer offer the Chat / Work / All filter beside
the **Recents** heading, so this mix cannot be changed in the app.

This opt-in feature makes the ChatGPT product sidebar show ChatGPT
conversations only, the same result as the former **Chat** filter. Codex tasks
and local projects stay in the Codex product sidebar, which keeps its upstream
behavior. When Work is unavailable or ChatGPT is not usable, the upstream
fallbacks are unchanged. Account permissions, feature flags, authentication,
conversation requests, and server-side access checks are unchanged. This is a
history view, not a separate account or a migration of conversations.

## Enable

Add `chatgpt-sidebar-separate-history` to the `enabled` array in your local,
gitignored `linux-features/features.json`, then rebuild and restart ChatGPT
Community. It is disabled by default.

```json
{
  "enabled": ["chatgpt-sidebar-separate-history"]
}
```

Disable the feature and rebuild to restore the upstream mixed history. Older
builds of this feature stored a filter preference in the app profile; it is no
longer read and can remain there safely.

## Validation

```bash
node --test linux-features/chatgpt-sidebar-separate-history/test.js
```

Matching follows the semantic sidebar source selector, independently of chunk
hashes and minified aliases. The selector must assign the hard-coded `"all"`
source, derive the conversation filter from it, and publish both with the Work
visibility in its own result object. Missing, duplicate, or partially patched
contracts are preserved without changes.
