import { defineConfig } from "vitepress";

const SITE_URL = "https://jamesbrink.online/burnrate/";
const CURRENT_YEAR = new Date().getFullYear();

export default defineConfig({
  title: "Burnrate",
  description:
    "Pure-Rust egui menu-bar usage monitor for 18 AI coding harnesses, direct APIs, AWS Cost Explorer, and scriber local session insights across 21 harnesses.",
  base: "/burnrate/",
  lang: "en-US",
  cleanUrls: true,
  lastUpdated: true,
  appearance: "force-dark",
  sitemap: { hostname: SITE_URL },

  head: [
    ["link", { rel: "icon", type: "image/png", href: "/burnrate/favicon.png" }],
    ["meta", { name: "theme-color", content: "#f36c3d" }],
    ["meta", { property: "og:type", content: "website" }],
    ["meta", { property: "og:title", content: "Burnrate" }],
    [
      "meta",
      {
        property: "og:description",
        content:
          "Know your burn. A menu-bar monitor for AI provider quotas, credits, and spend.",
      },
    ],
    ["meta", { property: "og:url", content: SITE_URL }],
    [
      "meta",
      {
        property: "og:image",
        content: `${SITE_URL}screenshots/preferences.png`,
      },
    ],
    ["meta", { name: "twitter:card", content: "summary_large_image" }],
  ],

  themeConfig: {
    logo: "/logo.svg",

    nav: [
      { text: "Guide", link: "/guide/what-is-burnrate", activeMatch: "/guide/" },
      { text: "Providers", link: "/providers/claude-code", activeMatch: "/providers/" },
      {
        text: "Download",
        link: "https://github.com/jamesbrink/burnrate/releases/latest",
      },
    ],

    sidebar: [
      {
        text: "Guide",
        items: [
          { text: "What is Burnrate?", link: "/guide/what-is-burnrate" },
          { text: "Installation", link: "/guide/installation" },
          { text: "Getting Started", link: "/guide/getting-started" },
          { text: "Configuration", link: "/guide/configuration" },
          { text: "Local Insights", link: "/guide/local-insights" },
          { text: "Troubleshooting", link: "/guide/troubleshooting" },
        ],
      },
      {
        text: "Providers",
        items: [
          { text: "Claude Code", link: "/providers/claude-code" },
          { text: "Codex", link: "/providers/codex" },
          { text: "GitHub Copilot", link: "/providers/github-copilot" },
          { text: "Nous Portal", link: "/providers/nous-portal" },
          { text: "OpenRouter", link: "/providers/openrouter" },
          { text: "Runpod", link: "/providers/runpod" },
          { text: "AWS", link: "/providers/aws" },
        ],
      },
    ],

    socialLinks: [
      { icon: "github", link: "https://github.com/jamesbrink/burnrate" },
    ],

    search: { provider: "local" },

    editLink: {
      pattern: "https://github.com/jamesbrink/burnrate/edit/main/website/:path",
      text: "Edit this page on GitHub",
    },

    footer: {
      message: "Released under the MIT License.",
      copyright: `Copyright © 2025–<span data-current-year>${CURRENT_YEAR}</span> James Brink`,
    },
  },
});
