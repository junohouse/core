import { useEffect, useRef } from "react";
// Straight at the editor and the one language we need. The package's barrel registers every
// language it ships, which is a few megabytes of Bicep and COBOL for a YAML pane.
import * as monaco from "monaco-editor/editor/editor.api";
import editorWorker from "monaco-editor/editor/editor.worker?worker";
import "monaco-editor/languages/definitions/yaml/register";

/** Monaco is bundled, not fetched. The controller is a box that keeps working when the
 *  internet does not, and an editor that blanks out offline would make a liar of that. */
(self as unknown as { MonacoEnvironment: unknown }).MonacoEnvironment = {
  getWorker: () => new editorWorker(),
};

monaco.editor.defineTheme("juno", {
  base: "vs-dark",
  inherit: true,
  colors: { "editor.background": "#1e1f24", "editorGutter.background": "#1e1f24" },
  rules: [],
});

/** The rule as text. The same document the canvas builds — this is the other pair of hands
 *  on it, not a second format. */
export function CodeEditor({ value, onChange, height }: {
  value: string; onChange: (next: string) => void; height: number;
}) {
  const host = useRef<HTMLDivElement>(null);
  const editor = useRef<monaco.editor.IStandaloneCodeEditor>(null);
  // Typing feeds the document, which comes straight back as `value`; without this the model
  // would be rewritten under the cursor on every keystroke.
  const mine = useRef(false);

  useEffect(() => {
    if (!host.current) return;
    const ed = monaco.editor.create(host.current, {
      value,
      language: "yaml",
      theme: "juno",
      automaticLayout: true,
      minimap: { enabled: false },
      scrollBeyondLastLine: false,
      tabSize: 2,
      insertSpaces: true,
      fontSize: 12.5,
      fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
      renderLineHighlight: "none",
      padding: { top: 10, bottom: 10 },
    });
    editor.current = ed;
    const sub = ed.onDidChangeModelContent(() => {
      mine.current = true;
      onChange(ed.getValue());
      mine.current = false;
    });
    return () => { sub.dispose(); ed.dispose(); };
    // Mounted once: `value` and `onChange` are followed by the effect below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const ed = editor.current;
    if (ed && !mine.current && ed.getValue() !== value) ed.setValue(value);
  }, [value]);

  return <div ref={host} style={{ height, border: "1px solid var(--line)", borderRadius: 10 }} />;
}
