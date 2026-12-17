import { defineConfig } from "vitepress";

const SITE_URL = "https://jamesbrink.online/burnrate/";
const SITE_DESC =
  "Pure-Rust egui menu-bar monitor for 18 providers across subscriptions, APIs, cloud billing, and local harnesses — plus 21-source local insights.";
const CURRENT_YEAR = new Date().getFullYear();

export default defineConfig({
  title: "Burnrate",
  description: SITE_DESC,
  base: "/burnrate/",
  lang: "en-US",
  cleanUrls: true,
  lastUpdated: true,
  appearance: { initialValue: "dark" },
  sitemap: { hostname: SITE_URL },

  head: [
    ["link", { rel: "icon", type: "image/png", href: "/burnrate/favicon.png" }],
    ["meta", { name: "theme-color", content: "#101216" }],
    ["meta", { property: "og:type", content: "website" }],
    ["meta", { property: "og:image", content: `${SITE_URL}og-card.png` }],
    ["meta", { property: "og:image:width", content: "1200" }],
    ["meta", { property: "og:image:height", content: "630" }],
    [
      "meta",
      {
        property: "og:image:alt",
        content: "Burnrate menu showing AI quotas, reset times, API credits and cloud spend",
      },
    ],
    ["meta", { name: "twitter:card", content: "summary_large_image" }],
    ["meta", { name: "twitter:image", content: `${SITE_URL}og-card.png` }],
  ],

  transformHead({ pageData }) {
    const pageTitle =
      pageData.relativePath === "index.md"
        ? "Burnrate — AI usage at a glance"
        : `${pageData.title} | Burnrate`;
    const pageDesc = pageData.description || SITE_DESC;
    const relUrl = pageData.relativePath
      .replace(/(^|\/)index\.md$/, "$1")
      .replace(/\.md$/, "");
    const pageUrl = `${SITE_URL}${relUrl}`;

    return [
      ["meta", { property: "og:title", content: pageTitle }],
      ["meta", { property: "og:description", content: pageDesc }],
      ["meta", { property: "og:url", content: pageUrl }],
      ["meta", { name: "twitter:title", content: pageTitle }],
      ["meta", { name: "twitter:description", content: pageDesc }],
    ];
  },

  themeConfig: {
    logo: "/favicon.png",

    nav: [
      { text: "Tour", link: "/#product-tour" },
      { text: "Guide", link: "/guide/what-is-burnrate", activeMatch: "/guide/" },
      { text: "Providers", link: "/#providers", activeMatch: "/providers/" },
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
          { text: "Agent Integration & CLI", link: "/guide/agent-integration" },
          { text: "Troubleshooting", link: "/guide/troubleshooting" },
        ],
      },
      {
        text: "Providers",
        items: [
          { text: "Claude Code", link: "/providers/claude-code" },
          { text: "Codex", link: "/providers/codex" },
          { text: "Antigravity", link: "/providers/antigravity" },
          { text: "API accounts", link: "/providers/api-accounts" },
          { text: "Local tools", link: "/providers/local-tools" },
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
