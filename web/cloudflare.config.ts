// Phoenix Live static site config for Cloudflare Workers.
import type { CloudflareConfig } from "cf/config";

export default {
	worker: {
		name: "phoenix-live",
		compatibilityDate: "2026-12-01",
		assets: {
			htmlHandling: "auto-trailing-slash",
			notFoundHandling: "none",
		},
	},
} satisfies CloudflareConfig;
