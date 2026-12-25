<script lang="ts">
  // The Ask tab: a question in words becomes an editable query, an editable
  // aggregation and a chart. Both queries run in a read-only session with a
  // 30-second limit (the core enforces that, not this view).
  import { onMount, tick } from "svelte";
  import { CallError, call, errorMessage, waitJob } from "../ipc";
  import { looksLikeSql, READ_ONLY_KIND } from "../askInput";
  import { resolveChart } from "../chart";
  import { keyLabel } from "../sql";
  import { app, emptyEdits, type AskTab } from "../state.svelte";
  import type { AskJobResult, CatalogEntry, ChartKind, StatementResult } from "../types";
  import Chart from "./Chart.svelte";
  import Icon from "./Icon.svelte";
  import ResultPane from "./ResultPane.svelte";
  import SqlEditor from "./SqlEditor.svelte";

  let { tab }: { tab: AskTab } = $props();

  const MAX_ROWS = 500;
  let catalog = $state<CatalogEntry[]>([]);
  let questionEl = $state<HTMLTextAreaElement | null>(null);
  let split = $state(0.3);
  let asking = $state(false);
  let askJob = $state<string | null>(null);
  let sampledSoFar = $state(0);
  let askError = $state<string | null>(null);
  /** What the AI last wrote, to tell whether the person edited it since. */
  let lastAnswer: { query: string; aggregation: string } | null = null;
  const noEdits = emptyEdits();
  const noEdits2 = emptyEdits();

  const conn = $derived(app.connection(tab.connId));
  const dialect = $derived(app.dialect(tab.connId));
  const chart = $derived(tab.chart && tab.aggResult ? resolveChart(tab.chart, tab.aggResult, tab.chartOverride) : null);
  const aggSession = $derived(`${tab.id}:agg`);

  $effect(() => {
    void [tab.notice, tab.question, tab.sql, tab.aggSql, tab.chart, tab.chartOverride, tab.samples];
    app.schedulePersist();
  });

  onMount(() => {
    void app.catalog(tab.connId, tab.database).then((c) => (catalog = c)).catch(() => (catalog = []));
    tick().then(() => questionEl?.focus());
  });

  async function ask() {
    if (asking || !tab.question.trim()) return;
    asking = true;
    askError = null;
    sampledSoFar = 0;
    const text = tab.question.trim();
    let failedWith: string | null = null;
    if (looksLikeSql(text)) {
      // Valid SQL runs as written; only a failure sends it to Claude for a suggested fix.
      tab.queryRunning = true;
      try {
        const res = await runOne(text, tab.id);
        tab.notice = null;
        tab.sql = text;
        tab.aggSql = "";
        tab.chart = null;
        tab.chartOverride = null;
        tab.aggResult = null;
        tab.aggError = null;
        tab.queryError = null;
        tab.queryResult = res;
        tab.explanation = "That is valid SQL, so it ran as written.";
        tab.answerInfo = "";
        lastAnswer = null;
        asking = false;
        return;
      } catch (e) {
        if (e instanceof CallError && e.kind === READ_ONLY_KIND) {
          askError = e.message;
          asking = false;
          return;
        }
        failedWith = errorMessage(e);
      } finally {
        tab.queryRunning = false;
      }
    }
    const edited = lastAnswer && (tab.sql !== lastAnswer.query || tab.aggSql !== lastAnswer.aggregation);
    try {
      const { jobId } = await call<{ jobId: string }>("ai_ask", {
        connId: tab.connId,
        database: tab.database,
        question: tab.question,
        failedWith,
        samples: tab.samples,
        currentQuery: edited ? tab.sql : null,
        currentAggregation: edited ? tab.aggSql : null,
      });
      askJob = jobId;
      const st = await waitJob<AskJobResult>(jobId, (n) => (sampledSoFar = n));
      if (st.state === "failed") askError = st.error?.message ?? "The AI call failed";
      else if (st.state === "cancelled") askError = null;
      else if (st.result) {
        const { answer } = st.result;
        tab.chartOverride = null;
        tab.queryResult = null;
        tab.aggResult = null;
        if (!answer.answerable) {
          // Nothing to run: say what is missing instead of showing SQL about something else.
          tab.sql = "";
          tab.aggSql = "";
          tab.chart = null;
          tab.explanation = answer.explanation;
          tab.notice = { missing: answer.missing, whereToLook: answer.where_to_look };
          tab.answerInfo = `${st.result.tables} tables · ${(st.result.elapsedMs / 1000).toFixed(1)} s`;
          lastAnswer = null;
          return;
        }
        tab.notice = null;
        if (answer.kind === "fix") {
          // A suggestion, not a result: the person reads it and presses Run.
          tab.sql = answer.query;
          tab.aggSql = "";
          tab.chart = null;
          tab.aggError = null;
          tab.queryError = null;
          tab.explanation = `This looks like a query with a mistake (${failedWith}). Suggested fix, not run yet: ${answer.explanation}`;
          tab.answerInfo = "";
          lastAnswer = { query: answer.query, aggregation: "" };
          return;
        }
        tab.sql = answer.query;
        tab.aggSql = answer.aggregation;
        tab.explanation = answer.explanation;
        tab.chart = answer.chart;
        tab.chartOverride = null;
        tab.answerInfo = `${st.result.tables} tables${st.result.sampledColumns ? `, ${st.result.sampledColumns} columns with sample values` : ""} · ${(st.result.elapsedMs / 1000).toFixed(1)} s`;
        lastAnswer = { query: answer.query, aggregation: answer.aggregation };
        tab.queryResult = null;
        tab.aggResult = null;
        // The person chose to run right after the answer; both stay read-only.
        void runQuery();
        void runAgg();
      }
    } catch (e) {
      askError = errorMessage(e);
    } finally {
      asking = false;
      askJob = null;
    }
  }

  async function cancelAsk() {
    if (askJob) await call("job_cancel", { id: askJob }).catch(() => {});
  }

  async function runOne(sql: string, sessionId: string): Promise<StatementResult> {
    return call<StatementResult>("ask_run", { connId: tab.connId, database: tab.database, sessionId, sql, maxRows: MAX_ROWS });
  }

  async function runQuery() {
    if (tab.queryRunning || !tab.sql.trim()) return;
    tab.queryRunning = true;
    tab.queryError = null;
    try {
      tab.queryResult = await runOne(tab.sql, tab.id);
    } catch (e) {
      tab.queryError = errorMessage(e);
    } finally {
      tab.queryRunning = false;
    }
  }

  async function runAgg() {
    if (tab.aggRunning || !tab.aggSql.trim()) return;
    tab.aggRunning = true;
    tab.aggError = null;
    try {
      tab.aggResult = await runOne(tab.aggSql, aggSession);
    } catch (e) {
      tab.aggError = errorMessage(e);
    } finally {
      tab.aggRunning = false;
    }
  }

  async function cancelRuns() {
    for (const s of [tab.id, aggSession]) await call("query_cancel", { sessionId: s }).catch(() => {});
  }

  function makeRegular() {
    app.askToConsole(tab);
  }

  function openInConsole(sql: string) {
    app.openConsole(tab.connId, tab.database, sql);
  }

  function onQuestionKey(e: KeyboardEvent) {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void ask();
    }
  }

  function exportQuery() {
    if (tab.queryResult) app.modal = { kind: "export", connId: tab.connId, database: tab.database, sql: tab.queryResult.sql, table: null };
  }

  function startDrag(e: MouseEvent) {
    e.preventDefault();
    const box = (e.currentTarget as HTMLElement).parentElement!.getBoundingClientRect();
    const move = (m: MouseEvent) => (split = Math.min(0.8, Math.max(0.2, (m.clientY - box.top) / box.height)));
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }

  const KINDS: [ChartKind, string][] = [
    ["bar", "Bar"],
    ["line", "Line"],
    ["number", "Number"],
    ["table", "Table"],
  ];
  const shownKind = $derived(chart?.kind ?? null);
</script>

<div class="ask">
  <div class="top">
    <div class="qrow">
      <textarea
        bind:this={questionEl}
        bind:value={tab.question}
        rows="3"
        placeholder="Ask in your own words, for example: which shops went live last month, by platform?"
        spellcheck="true"
        onkeydown={onQuestionKey}
      ></textarea>
      <div class="qbtns">
        {#if asking}
          <button class="icon stop" onclick={cancelAsk}><Icon name="stop" /> Cancel</button>
        {:else}
          <button class="primary askbtn" disabled={!tab.question.trim()} title="Ask ({keyLabel('Mod+Enter')})" onclick={ask}>
            <Icon name="spark" size={13} /> Ask
          </button>
        {/if}
      </div>
    </div>
    <div class="meta">
      {#if asking}
        <span class="muted"><span class="spinner"></span> {sampledSoFar > 0 ? `Reading sample values (${sampledSoFar})…` : "Asking Claude…"}</span>
      {:else if askError}
        <span class="error-text">{askError}</span>
      {:else if tab.explanation && !tab.notice}
        <span class="expl">{tab.explanation}</span>
        <span class="faint info">{tab.answerInfo}</span>
      {:else}
        <span class="faint">Claude sees table and column names, the shop note{tab.samples ? " and a few sample values" : ""}. Queries run read-only with a 30-second limit.</span>
      {/if}
      <span class="grow"></span>
      <label class="check" title="Send a few example values of short text columns, so filters use real spellings. Columns that look personal (names, emails, tokens) are skipped.">
        <input type="checkbox" bind:checked={tab.samples} /> sample values
      </label>
      <button class="link" onclick={() => (app.modal = { kind: "askContext" })}>Context: shop.md (edit)</button>
      <button class="link" disabled={asking} title="Remove the Ask box, aggregation and chart; keep the query and its result in an ordinary console tab" onclick={makeRegular}>Make regular tab</button>
    </div>
  </div>

  {#if tab.notice}
    <div class="notice" role="alert">
      <div><b>Cannot answer this from {conn?.name ?? "this connection"}{tab.database ? ` (${tab.database})` : ""}.</b></div>
      <div><span class="faint">Looked for:</span> {tab.notice.missing}</div>
      {#if tab.notice.whereToLook}<div><span class="faint">Likely in:</span> {tab.notice.whereToLook}</div>{/if}
    </div>
  {/if}

  <div class="split" style="grid-template-rows: {split}fr 5px {1 - split}fr">
    <div class="editors">
      {#each [{ label: "Query", key: "query" }, { label: "Aggregation", key: "agg" }] as ed}
        {@const isQuery = ed.key === "query"}
        <section class="ed">
          <div class="edhead">
            <span class="lbl">{ed.label}</span>
            <button class="icon run" title="Run ({keyLabel('Mod+Enter')})" disabled={isQuery ? tab.queryRunning : tab.aggRunning} onclick={isQuery ? runQuery : runAgg}>
              <Icon name="play" /> Run
            </button>
            {#if isQuery ? tab.queryRunning : tab.aggRunning}
              <button class="icon stop" title="Cancel ({keyLabel('Mod+.')})" onclick={cancelRuns}><Icon name="stop" /></button>
              <span class="muted"><span class="spinner"></span></span>
            {/if}
            <span class="grow"></span>
            <button class="link" disabled={!(isQuery ? tab.sql : tab.aggSql).trim()} onclick={() => openInConsole(isQuery ? tab.sql : tab.aggSql)}>Open in console</button>
          </div>
          <div class="edbody">
            {#if isQuery}
              <SqlEditor bind:value={tab.sql} {dialect} {catalog} defaultSchema={conn?.engine === "mysql" ? tab.database : ""} onRun={runQuery} onRunAll={runQuery} onCancel={cancelRuns} />
            {:else}
              <SqlEditor bind:value={tab.aggSql} {dialect} {catalog} defaultSchema={conn?.engine === "mysql" ? tab.database : ""} onRun={runAgg} onRunAll={runAgg} onCancel={cancelRuns} />
            {/if}
          </div>
        </section>
      {/each}
    </div>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="divider" onmousedown={startDrag}></div>
    <div class="outs">
      <section class="out">
        {#if tab.queryError}
          <div class="errbar"><span class="error-text">{tab.queryError}</span><button class="icon" title="Dismiss" onclick={() => (tab.queryError = null)}><Icon name="x" size={12} /></button></div>
        {/if}
        {#if tab.queryResult}
          <ResultPane result={tab.queryResult} edits={noEdits} connId={tab.connId} onSubmit={() => {}} onExport={exportQuery}>
            {#snippet status()}
              <span>{tab.queryResult!.rows.length.toLocaleString()} row{tab.queryResult!.rows.length === 1 ? "" : "s"}</span>
              {#if tab.queryResult!.truncated}<span class="warn">first {MAX_ROWS} rows</span>{/if}
              <span>{tab.queryResult!.elapsedMs} ms</span>
            {/snippet}
          </ResultPane>
        {:else if !tab.queryError}
          <div class="empty faint">{tab.queryRunning ? "Running…" : "The query's rows appear here."}</div>
        {/if}
      </section>
      <section class="out chartpane">
        <div class="charthead">
          <span class="lbl">Chart</span>
          {#each KINDS as [k, label]}
            <button class="seg" class:on={shownKind === k} disabled={!tab.aggResult} onclick={() => (tab.chartOverride = k)}>{label}</button>
          {/each}
          {#if chart?.note}<span class="faint note" title={chart.note}>{chart.note}</span>{/if}
          <span class="grow"></span>
          {#if tab.aggResult}<span class="faint">{tab.aggResult.rows.length} row{tab.aggResult.rows.length === 1 ? "" : "s"}</span>{/if}
        </div>
        <div class="chartbody">
          {#if tab.aggError}
            <div class="errbar"><span class="error-text">{tab.aggError}</span><button class="icon" title="Dismiss" onclick={() => (tab.aggError = null)}><Icon name="x" size={12} /></button></div>
          {/if}
          {#if chart && tab.aggResult}
            {#if chart.kind === "table"}
              <ResultPane result={tab.aggResult} edits={noEdits2} connId={tab.connId} showFilter={false} onSubmit={() => {}} />
            {:else}
              <Chart {chart} />
            {/if}
          {:else if !tab.aggError}
            <div class="empty faint">{tab.aggRunning ? "Running…" : "The aggregation is charted here."}</div>
          {/if}
        </div>
      </section>
    </div>
  </div>
</div>

<style>
  .ask {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .top {
    flex: none;
    padding: 8px 10px 6px;
    border-bottom: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .qrow {
    display: flex;
    gap: 8px;
    align-items: stretch;
  }
  textarea {
    flex: 1;
    resize: vertical;
    min-height: 54px;
    max-height: 180px;
    font-size: 14px;
    line-height: 1.4;
    padding: 7px 10px;
    font-family: var(--font-ui);
  }
  .qbtns {
    display: flex;
    flex-direction: column;
    justify-content: flex-start;
  }
  .askbtn,
  .qbtns .stop {
    padding: 6px 16px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-weight: 500;
  }
  .meta {
    display: flex;
    align-items: baseline;
    gap: 12px;
    font-size: 12px;
    min-height: 18px;
  }
  .expl {
    color: var(--text);
  }
  .info {
    white-space: nowrap;
  }
  .grow {
    flex: 1;
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--text-muted);
    white-space: nowrap;
  }
  .check input {
    margin: 0;
  }
  button.link {
    border: none;
    background: none;
    color: var(--accent);
    padding: 0;
    font-size: 12px;
    white-space: nowrap;
  }
  button.link:hover:not(:disabled) {
    text-decoration: underline;
    background: none;
  }
  .notice {
    flex: none;
    padding: 8px 12px;
    background: var(--mod-bg);
    border-bottom: 1px solid var(--border);
    font-size: 12.5px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .split {
    flex: 1;
    min-height: 0;
    display: grid;
  }
  .editors,
  .outs {
    min-height: 0;
    display: grid;
    grid-template-columns: 1fr 1fr;
  }
  .ed,
  .out {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .ed + .ed,
  .out + .out {
    border-left: 1px solid var(--border);
  }
  .edhead,
  .charthead {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 3px 8px;
    min-height: 30px;
    background: var(--bg-side);
    border-bottom: 1px solid var(--border);
    font-size: 12px;
    flex: none;
  }
  .lbl {
    font-weight: 600;
    margin-right: 4px;
  }
  .run {
    color: var(--ok) !important;
    font-weight: 500;
  }
  .stop:not(:disabled) {
    color: var(--danger) !important;
  }
  .edbody {
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }
  .divider {
    background: var(--border);
    cursor: row-resize;
    height: 5px;
    border-top: 2px solid var(--bg);
    border-bottom: 2px solid var(--bg);
  }
  .errbar {
    display: flex;
    gap: 8px;
    padding: 8px 10px;
    background: var(--danger-soft);
    border-bottom: 1px solid var(--border);
    max-height: 40%;
    overflow: auto;
    flex: none;
  }
  .errbar .error-text {
    flex: 1;
    font-family: var(--font-mono);
    font-size: 12px;
  }
  .empty {
    padding: 16px;
    font-size: 12px;
  }
  .chartbody {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .chartbody > :global(*) {
    flex: 1;
    min-height: 0;
  }
  .chartbody > :global(.errbar) {
    flex: none;
  }
  .seg {
    border: 1px solid var(--border-strong);
    background: transparent;
    padding: 1px 9px;
    font-size: 12px;
    border-radius: 5px;
    color: var(--text-muted);
  }
  .seg.on {
    background: var(--accent-soft);
    border-color: var(--accent);
    color: var(--text);
  }
  .note {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
    margin-left: 6px;
  }
  .warn {
    color: var(--warn);
  }
</style>
