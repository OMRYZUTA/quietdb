<script lang="ts">
  // Bar, line and number charts drawn as plain SVG: no chart library, colors
  // from the app's own theme variables so light and dark both work.
  import { formatNumber, niceTicks, type ResolvedChart } from "../chart";

  let { chart }: { chart: ResolvedChart } = $props();

  const COLORS = ["var(--accent)", "var(--tag-orange)", "var(--tag-green)", "var(--tag-purple)"];
  const M = { top: 14, right: 14, bottom: 46, left: 46 };

  let width = $state(480);
  let height = $state(260);
  let hover = $state<number | null>(null);

  const innerW = $derived(Math.max(40, width - M.left - M.right));
  const innerH = $derived(Math.max(40, height - M.top - M.bottom));
  const maxValue = $derived(Math.max(0, ...chart.series.flatMap((s) => s.values.map((v) => v ?? 0))));
  const ticks = $derived(niceTicks(maxValue));
  const top = $derived(ticks[ticks.length - 1] || 1);
  const n = $derived(chart.labels.length);
  const slot = $derived(innerW / Math.max(1, n));
  const every = $derived(Math.max(1, Math.ceil(n / Math.max(1, Math.floor(innerW / 70)))));
  const y = (v: number) => M.top + innerH - (v / top) * innerH;
  const cx = (i: number) => M.left + slot * (i + 0.5);

  function short(s: string, max = 12): string {
    return s.length > max ? s.slice(0, max - 1) + "…" : s;
  }

  const bw = $derived(Math.max(2, Math.min(40, (slot * 0.7) / chart.series.length)));

  /** Bar with rounded top corners, anchored to the baseline. */
  function barPath(x: number, v: number): string {
    const h = Math.max(0, y(0) - y(v));
    const r = Math.min(4, h, bw / 2);
    const x2 = x + bw;
    const t = y(v);
    return `M${x},${y(0)}V${t + r}Q${x},${t} ${x + r},${t}H${x2 - r}Q${x2},${t} ${x2},${t + r}V${y(0)}Z`;
  }

  function linePath(values: (number | null)[]): string {
    let d = "";
    let pen = false;
    values.forEach((v, i) => {
      if (v === null) {
        pen = false;
        return;
      }
      d += `${pen ? "L" : "M"}${cx(i)},${y(v)}`;
      pen = true;
    });
    return d;
  }
</script>

{#if chart.kind === "number"}
  <div class="number" role="img" aria-label="{chart.valueLabel}: {chart.value}">
    <div class="big">{chart.value === null ? "–" : Number.isFinite(Number(chart.value)) ? Number(chart.value).toLocaleString() : chart.value}</div>
    <div class="cap">{chart.valueLabel}</div>
  </div>
{:else}
  <div class="wrap" bind:clientWidth={width} bind:clientHeight={height}>
    {#if chart.title}<div class="title">{chart.title}</div>{/if}
    <svg {width} height={Math.max(80, height - (chart.title ? 22 : 0))} role="img" aria-label={chart.title || "chart"} onmouseleave={() => (hover = null)}>
      {#each ticks as t}
        <line x1={M.left} x2={M.left + innerW} y1={y(t)} y2={y(t)} class="grid" class:base={t === 0} />
        <text x={M.left - 6} y={y(t) + 4} class="tick" text-anchor="end">{formatNumber(t)}</text>
      {/each}
      {#each chart.labels as label, i}
        {#if i % every === 0}
          <text x={cx(i)} y={y(0) + 16} class="tick" text-anchor="middle">{short(label, Math.max(4, Math.floor((slot * every) / 6.5)))}</text>
        {/if}
      {/each}
      {#if chart.kind === "bar"}
        {#each chart.labels as _, i}
          {#each chart.series as s, k}
            {@const v = s.values[i]}
            {#if v !== null && v > 0}
              <path d={barPath(cx(i) - (bw * chart.series.length) / 2 + bw * k + 1, v)} fill={COLORS[k]} opacity={hover === null || hover === i ? 1 : 0.45} />
            {/if}
          {/each}
        {/each}
      {:else}
        {#each chart.series as s, k}
          <path d={linePath(s.values)} fill="none" stroke={COLORS[k]} stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />
          {#if n <= 40}
            {#each s.values as v, i}
              {#if v !== null}<circle cx={cx(i)} cy={y(v)} r="3.5" fill={COLORS[k]} stroke="var(--bg)" stroke-width="2" />{/if}
            {/each}
          {/if}
        {/each}
      {/if}
      {#if hover !== null}
        <line x1={cx(hover)} x2={cx(hover)} y1={M.top} y2={y(0)} class="cross" />
      {/if}
      {#each chart.labels as label, i}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <rect x={M.left + slot * i} y={M.top} width={slot} height={innerH} fill="transparent" onmouseenter={() => (hover = i)}>
          <title>{label}{chart.series.map((s) => `\n${s.name}: ${s.values[i] ?? "null"}`).join("")}</title>
        </rect>
      {/each}
    </svg>
    {#if chart.series.length > 1}
      <div class="legend">
        {#each chart.series as s, k}<span><i style="background: {COLORS[k]}"></i>{s.name}</span>{/each}
      </div>
    {:else if chart.series[0]}
      <div class="legend"><span><i style="background: {COLORS[0]}"></i>{chart.series[0].name}</span></div>
    {/if}
  </div>
{/if}

<style>
  .wrap {
    height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .title {
    font-size: 12px;
    font-weight: 600;
    padding: 2px 6px 0;
    height: 22px;
    flex: none;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  svg {
    flex: none;
    display: block;
  }
  .grid {
    stroke: var(--border);
    stroke-width: 1;
  }
  .grid.base {
    stroke: var(--border-strong);
  }
  .tick {
    fill: var(--text-muted);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
  }
  .cross {
    stroke: var(--border-strong);
    stroke-dasharray: 3 3;
  }
  .legend {
    position: absolute;
    right: 12px;
    top: 4px;
    display: flex;
    gap: 12px;
    font-size: 11.5px;
    color: var(--text-muted);
  }
  .wrap {
    position: relative;
  }
  .legend i {
    display: inline-block;
    width: 9px;
    height: 9px;
    border-radius: 2px;
    margin-right: 5px;
  }
  .number {
    height: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 6px;
  }
  .big {
    font-size: 54px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    color: var(--accent);
  }
  .cap {
    color: var(--text-muted);
    font-family: var(--font-mono);
    font-size: 12px;
  }
</style>
