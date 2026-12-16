// Kōrero 1.58: links in AI-written text (notes, Ask answers). Only https links
// are clickable, and they open in the default browser, never in Kōrero.

/** The URL to open for `href`, or null when it must not be clickable. */
export function safeExternalLink(
  href: string | null | undefined,
): string | null {
  if (!href) return null;
  const trimmed = href.trim();
  if (trimmed.includes("\\")) return null;
  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  if (
    url.protocol !== "https:" ||
    !url.hostname ||
    url.username ||
    url.password
  )
    return null;
  return url.href;
}
