import type { Theme } from "vitepress";
import DefaultTheme from "vitepress/theme-without-fonts";
import "@fontsource-variable/bricolage-grotesque";
import "@fontsource-variable/instrument-sans";
import "@fontsource/ibm-plex-mono/400.css";
import "@fontsource/ibm-plex-mono/500.css";
import Layout from "./Layout.vue";
import ProductShowcase from "./components/ProductShowcase.vue";
import ProviderMatrix from "./components/ProviderMatrix.vue";
import "./custom.css";

export default {
  extends: DefaultTheme,
  Layout,
  enhanceApp({ app }) {
    app.component("ProductShowcase", ProductShowcase);
    app.component("ProviderMatrix", ProviderMatrix);
  },
} satisfies Theme;
