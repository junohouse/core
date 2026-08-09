import { useMemo } from "react";
import { marked } from "marked";
import DOMPurify from "dompurify";

/** Markdown from somewhere else, rendered.
 *
 *  Sanitised rather than trusted: a readme arrives inside a `.junodrv` somebody downloaded, and
 *  a driver package is third-party code. Markdown allows raw HTML, so without this a driver
 *  could put a script in its documentation and have the configurator run it.
 */
export function Markdown({ text }: { text: string }) {
  const html = useMemo(
    () => DOMPurify.sanitize(marked.parse(text, { async: false }) as string),
    [text],
  );
  return <div className="md" dangerouslySetInnerHTML={{ __html: html }} />;
}
