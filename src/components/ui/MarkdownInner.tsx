import React from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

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
const MarkdownInner: React.FC<{ children: string }> = ({ children }) => (
  <ReactMarkdown remarkPlugins={[remarkGfm]} disallowedElements={["img"]}>
    {children}
  </ReactMarkdown>
);

export default MarkdownInner;
