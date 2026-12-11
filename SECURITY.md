# Security

Phoenix Live is a free open-source project. If you find a security problem, reports are very welcome, but read this first so nobody expects what isn't on offer.

## No bounty, no warranty, no obligations

- **There is no bug bounty.** Reports are not paid or rewarded in any way. All you get is a thank-you, and a mention in the release notes if you want one.
- **Phoenix Live comes as is, with no warranty of any kind.** Its authors are not liable for any damage that comes from using it: see sections 15 and 16 of the [GPL-3.0](LICENSE). Sending a report doesn't change that, and it creates no contract, commitment or relationship of any kind.
- **Everything is best effort.** There is no guaranteed response time, no disclosure deadline and no promise to fix a given issue. Problems get looked at when there is time.

## Reporting a vulnerability

Report it privately from the **Security** tab of `https://github.com/mohamedelbanna576/phoenix-live`, with **Report a vulnerability**. Please don't open a public issue or pull request about it until a fix is out.

Include the Phoenix Live and OS (Windows / macOS) versions, how to reproduce it and what an attacker could get out of it. Only the latest release gets fixes.

## What counts

Examples of what is in scope:

- Stream keys or sign-in tokens leaking, whether into logs, recordings or the network, or to a destination they don't belong to.
- Remote input that makes the app run code, read your files or crash. That covers chat messages, server and platform API responses, and pages in a browser source.
- Getting the built-in updater to install an untrusted release.

Out of scope:

- Anything that needs access to your machine or user account already. Settings, stream keys and tokens live in `%APPDATA%\PhoenixLive\config.json` (Windows) or `~/Library/Application Support/PhoenixLive/config.json` (macOS).
- OAuth client IDs and desktop client secrets built into the app.
- Unofficial third-party builds and forks.
- Twitch, YouTube, Kick, TikTok, Instagram, X, Facebook and any other platform. Report their problems to them.
