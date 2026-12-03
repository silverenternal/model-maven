import React, { useEffect, useRef } from "react";
import { EditorView, basicSetup } from "codemirror";
import { python } from "@codemirror/lang-python";

export function CodeEditor({ source, editable = false, change, line, label }) {
  const host = useRef(null);
  const editor = useRef(null);
  const onChange = useRef(change);
  onChange.current = change;

  useEffect(() => {
    const view = new EditorView({
      doc: source,
      parent: host.current,
      extensions: [
        basicSetup, python(), EditorView.editable.of(editable),
        EditorView.contentAttributes.of({ "aria-label": label }),
        EditorView.updateListener.of(update => {
          if (update.docChanged) onChange.current?.(update.state.doc.toString());
        }),
      ],
    });
    editor.current = view;
    return () => { editor.current = null; view.destroy(); };
  }, [source, editable, label]);

  useEffect(() => {
    const view = editor.current;
    if (!view || !line || line > view.state.doc.lines) return;
    const position = view.state.doc.line(line).from;
    view.dispatch({ selection: { anchor: position }, scrollIntoView: true });
  }, [source, line]);

  return <div className="code-editor" ref={host} />;
}
