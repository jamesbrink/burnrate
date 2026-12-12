import type { Theme } from "vitepress";
import DefaultTheme from "vitepress/theme-without-fonts";
import "@fontsource-variable/bricolage-grotesque";
import "@fontsource-variable/instrument-sans";
import "@fontsource/ibm-plex-mono/400.css";
import "./custom.css";

function syncCopyrightYear() {
  if (typeof document === "undefined") return;
  const year = String(new Date().getFullYear());
  document.querySelectorAll("[data-current-year]").forEach((el) => {
    if (el.textContent !== year) {
      el.textContent = year;
    }
  });
}

export default {
  extends: DefaultTheme,
  enhanceApp({ router }) {
    if (typeof window === "undefined") return;
    window.addEventListener("DOMContentLoaded", syncCopyrightYear);
    queueMicrotask(syncCopyrightYear);
    const prev = router.onAfterRouteChange;
    router.onAfterRouteChange = (to) => {
      prev?.(to);
      queueMicrotask(syncCopyrightYear);
    };
  },
} satisfies Theme;
