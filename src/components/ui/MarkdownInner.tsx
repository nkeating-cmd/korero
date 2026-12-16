import React from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { Components } from "react-markdown";
import { openUrl } from "@tauri-apps/plugin-opener";
import { safeExternalLink } from "../../lib/links";

/**
 * Kōrero fork (v1.13.4): the actual markdown renderer, isolated in its own
 * module so React.lazy can split react-markdown + remark-gfm (~180 KB) out of
 * the main bundle. Import via `ui/Markdown`, not directly.
 */
// Kōrero 1.56 (security scan): this renders text a model wrote (notes, Ask
// answers). An image in it is fetched with no click, and on Windows an
// asset.localhost image path can name a network share, which sends the
// user's Windows sign-in hash to a host the model was talked into naming.
// Notes never need images, so they are not rendered.
// Kōrero 1.58: a link used to navigate Kōrero's own window. An https link now
// opens in the default browser; any other link is plain text.
const components: Components = {
  a: ({ href, children }) => {
    const url = safeExternalLink(href);
    if (!url) return <span>{children}</span>;
    return (
      <a
        href={url}
        title={url}
        onClick={(e) => {
          e.preventDefault();
          void openUrl(url).catch(() => {});
        }}
      >
        {children}
      </a>
    );
  },
};

const MarkdownInner: React.FC<{ children: string }> = ({ children }) => (
  <ReactMarkdown
    remarkPlugins={[remarkGfm]}
    disallowedElements={["img"]}
    components={components}
  >
    {children}
  </ReactMarkdown>
);

export default MarkdownInner;
