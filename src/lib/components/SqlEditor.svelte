<script lang="ts">
  import { onMount } from "svelte";
  import { EditorState, Compartment, StateEffect, StateField, Prec, type Extension } from "@codemirror/state";
  import {
    EditorView,
    keymap,
    lineNumbers,
    highlightActiveLine,
    highlightActiveLineGutter,
    drawSelection,
    Decoration,
    type DecorationSet,
  } from "@codemirror/view";
  import { defaultKeymap, history, historyKeymap, indentWithTab, toggleComment } from "@codemirror/commands";
  import { indentOnInput, bracketMatching, syntaxHighlighting, HighlightStyle } from "@codemirror/language";
  import { autocompletion, closeBrackets, closeBracketsKeymap, completionKeymap, type Completion } from "@codemirror/autocomplete";
  import { highlightSelectionMatches, searchKeymap } from "@codemirror/search";
  import { sql, PostgreSQL, MySQL, type SQLNamespace } from "@codemirror/lang-sql";
  import { tags as t } from "@lezer/highlight";
  import type { CatalogEntry, Dialect } from "../types";
  import { shortType } from "../sql";

  let {
    value = $bindable(""),
    dialect,
    catalog = [],
    defaultSchema = "",
    onRun,
    onRunAll,
    onCancel,
  }: {
    value?: string;
    dialect: Dialect;
    catalog?: CatalogEntry[];
    defaultSchema?: string;
    onRun: (doc: string, from: number, to: number, hasSelection: boolean) => void;
    onRunAll: () => void;
    onCancel: () => void;
  } = $props();

  let host: HTMLDivElement;
  let view: EditorView | null = null;
  const lang = new Compartment();

  const flashEffect = StateEffect.define<{ from: number; to: number } | null>();
  const flashField = StateField.define<DecorationSet>({
    create: () => Decoration.none,
    update(deco, tr) {
      deco = deco.map(tr.changes);
      for (const e of tr.effects) {
        if (e.is(flashEffect)) {
          deco = e.value && e.value.to > e.value.from ? Decoration.set([Decoration.mark({ class: "cm-ran" }).range(e.value.from, e.value.to)]) : Decoration.none;
        }
      }
      return deco;
    },
    provide: (f) => EditorView.decorations.from(f),
  });

  const highlight = HighlightStyle.define([
    { tag: t.keyword, color: "var(--syn-keyword)", fontWeight: "600" },
    { tag: t.string, color: "var(--syn-string)" },
    { tag: [t.number, t.bool, t.null], color: "var(--syn-number)" },
    { tag: [t.lineComment, t.blockComment], color: "var(--syn-comment)", fontStyle: "italic" },
    { tag: [t.typeName, t.standard(t.name)], color: "var(--syn-type)" },
    { tag: [t.operator, t.punctuation, t.separator], color: "var(--syn-punct)" },
    { tag: [t.special(t.name), t.special(t.string)], color: "var(--syn-ident)" },
  ]);

  const theme = EditorView.theme({
    "&": { height: "100%", fontSize: "13px", backgroundColor: "var(--bg)", color: "var(--text)" },
    ".cm-scroller": { fontFamily: "var(--font-mono)", lineHeight: "1.55" },
    ".cm-content": { caretColor: "var(--accent)", padding: "6px 0" },
    ".cm-gutters": { backgroundColor: "var(--bg)", color: "var(--text-faint)", border: "none", paddingRight: "4px" },
    ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--text-muted)" },
    ".cm-activeLine": { backgroundColor: "var(--bg-hover)" },
    "&.cm-focused .cm-cursor": { borderLeftColor: "var(--accent)", borderLeftWidth: "2px" },
    "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": { backgroundColor: "var(--sel-strong) !important" },
    ".cm-selectionMatch": { backgroundColor: "var(--sel)" },
    "&.cm-focused .cm-matchingBracket": { backgroundColor: "var(--accent-soft)", outline: "none" },
    ".cm-ran": { backgroundColor: "var(--accent-soft)", transition: "background-color .6s" },
    ".cm-tooltip": { backgroundColor: "var(--bg-raised)", border: "1px solid var(--border)", borderRadius: "6px", boxShadow: "var(--shadow)" },
    ".cm-tooltip-autocomplete ul li": { padding: "2px 8px !important", fontFamily: "var(--font-mono)", fontSize: "12.5px" },
    ".cm-tooltip-autocomplete ul li[aria-selected]": { backgroundColor: "var(--accent)", color: "var(--accent-text)" },
    ".cm-completionDetail": { color: "var(--text-faint)", fontStyle: "normal", marginLeft: "12px" },
    "li[aria-selected] .cm-completionDetail": { color: "var(--accent-text)", opacity: "0.8" },
    ".cm-panels": { backgroundColor: "var(--bg-side)", color: "var(--text)", borderColor: "var(--border)" },
    ".cm-searchMatch": { backgroundColor: "var(--mod-bg)" },
    ".cm-searchMatch-selected": { backgroundColor: "var(--sel-strong)" },
  });

  function namespace(entries: CatalogEntry[]): SQLNamespace {
    const ns: Record<string, Record<string, Completion[]>> = {};
    for (const e of entries) {
      const schema = (ns[e.schema] ??= {});
      schema[e.table] = e.columns.map((c) => ({ label: c.name, detail: shortType(c.typeName), type: "property" }));
    }
    return ns as unknown as SQLNamespace;
  }

  function langExt(d: Dialect, entries: CatalogEntry[], def: string): Extension {
    const schemaName = def || (d === "postgres" ? "public" : "");
    return sql({
      dialect: d === "mysql" ? MySQL : PostgreSQL,
      schema: namespace(entries),
      defaultSchema: schemaName || undefined,
      upperCaseKeywords: true,
    });
  }

  function runCurrent(): boolean {
    if (!view) return true;
    const s = view.state.selection.main;
    onRun(view.state.doc.toString(), s.from, s.to, !s.empty);
    return true;
  }

  onMount(() => {
    view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: value,
        extensions: [
          Prec.highest(
            keymap.of([
              { key: "Mod-Enter", run: runCurrent },
              { key: "Shift-Mod-Enter", run: () => (onRunAll(), true) },
              { key: "Mod-.", run: () => (onCancel(), true) },
              { key: "Mod-/", run: toggleComment },
            ]),
          ),
          lineNumbers(),
          highlightActiveLineGutter(),
          highlightActiveLine(),
          history(),
          drawSelection(),
          indentOnInput(),
          bracketMatching(),
          closeBrackets(),
          autocompletion({ activateOnTyping: true, icons: false }),
          highlightSelectionMatches(),
          keymap.of([...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...completionKeymap, indentWithTab]),
          lang.of(langExt(dialect, catalog, defaultSchema)),
          syntaxHighlighting(highlight),
          theme,
          flashField,
          EditorView.updateListener.of((u) => {
            if (u.docChanged) value = u.state.doc.toString();
          }),
          EditorView.contentAttributes.of({ spellcheck: "false", autocorrect: "off", autocapitalize: "off" }),
        ],
      }),
    });
    return () => view?.destroy();
  });

  // Keep the language config in sync with the connection's catalog.
  $effect(() => {
    const ext = langExt(dialect, catalog, defaultSchema);
    view?.dispatch({ effects: lang.reconfigure(ext) });
  });

  // External value changes (history insert, restore).
  $effect(() => {
    const v = value;
    if (view && v !== view.state.doc.toString()) {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: v } });
    }
  });

  export function focus() {
    view?.focus();
  }

  /** Runs the selection or the statement at the cursor, like Mod+Enter. */
  export function run() {
    runCurrent();
    view?.focus();
  }

  export function flash(from: number, to: number) {
    if (!view) return;
    view.dispatch({ effects: flashEffect.of({ from, to }) });
    setTimeout(() => view?.dispatch({ effects: flashEffect.of(null) }), 700);
  }

  export function insert(text: string) {
    if (!view) return;
    const s = view.state.selection.main;
    view.dispatch({ changes: { from: s.from, to: s.to, insert: text }, selection: { anchor: s.from + text.length } });
    view.focus();
  }
</script>

<div class="editor-host" bind:this={host}></div>

<style>
  .editor-host {
    height: 100%;
    overflow: hidden;
    --syn-keyword: #0b4fc4;
    --syn-string: #0a7d3c;
    --syn-number: #1750b8;
    --syn-comment: #8a9099;
    --syn-type: #8a3ab9;
    --syn-punct: #5b616b;
    --syn-ident: #9b5c00;
  }
  @media (prefers-color-scheme: dark) {
    .editor-host {
      --syn-keyword: #d08b5b;
      --syn-string: #8fbf73;
      --syn-number: #6fa8f7;
      --syn-comment: #6f757e;
      --syn-type: #c58fe8;
      --syn-punct: #a6abb3;
      --syn-ident: #e0b86a;
    }
  }
  .editor-host :global(.cm-editor) {
    height: 100%;
  }
  .editor-host :global(.cm-editor.cm-focused) {
    outline: none;
  }
</style>
