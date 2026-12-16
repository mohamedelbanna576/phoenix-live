# Contributing to Phoenix Live

## Report a bug

Search [existing issues](https://github.com/mohamedelbanna576/phoenix-live/issues) first. Include the app version, OS, GPU, encoder, canvas size and the smallest scene that reproduces the problem. For a performance report, include the frame rate and whether preview, recording and streaming were active.

Remove stream keys, OAuth tokens, private URLs, personal messages and local usernames from logs and screenshots. Report suspected security problems through the [security process](SECURITY.md).

## Change the app

1. Follow the [development guide](docs/DEVELOPMENT.md). Keep local credentials in the ignored `.env.local`.
2. Create a branch for one change. Keep native platform code in `crates/platform` and add both English and Spanish text for user-facing changes.
3. Add a regression test for a bug fix. Run `cargo test --workspace --locked` on the affected platform. Describe any skipped tests.
4. For the website, check `node --check web/main.js` and `node --check web/signal.js`, then review both languages on a phone-sized and desktop viewport.
5. Open a pull request with the reason, test evidence and screenshots for visual changes. Include the [measurement setup](docs/PERFORMANCE.md) for performance claims.

Use synthetic scenes or a local RTMP receiver for tests. Keep generated files under `target/` or `dist/`.
