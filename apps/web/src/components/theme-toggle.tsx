"use client";

import { useCallback } from "react";

/** Toggles data-theme on <html> and persists the choice. Theme is applied pre-paint in layout. */
export function ThemeToggle() {
  const toggle = useCallback(() => {
    const root = document.documentElement;
    const next = root.dataset.theme === "light" ? "dark" : "light";
    root.dataset.theme = next;
    try {
      localStorage.setItem("hm-theme", next);
    } catch {
      /* storage unavailable (private mode): theme still applies for this page */
    }
  }, []);

  return (
    <button
      type="button"
      onClick={toggle}
      className="inline-flex min-h-11 min-w-11 items-center justify-center rounded-md border border-border-control px-3 text-muted transition-colors duration-150 hover:text-text"
      aria-label="Toggle light and dark theme"
    >
      Theme
    </button>
  );
}
