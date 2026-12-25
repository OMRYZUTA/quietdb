<script lang="ts" module>
  // 16x16 stroke icons, drawn for this app.
  const PATHS: Record<string, string> = {
    chevron: "M6 4l4 4-4 4",
    server: "M3 3.5h10v4H3zM3 8.5h10v4H3zM5.5 5.5h.01M5.5 10.5h.01",
    database: "M3 4c0-1.1 2.2-2 5-2s5 .9 5 2v8c0 1.1-2.2 2-5 2s-5-.9-5-2zM3 4c0 1.1 2.2 2 5 2s5-.9 5-2M3 8c0 1.1 2.2 2 5 2s5-.9 5-2",
    schema: "M2 4.5h4.5l1.5 1.5H14v6.5H2z",
    table: "M2.5 3h11v10h-11zM2.5 6.5h11M2.5 9.8h11M6.5 6.5V13",
    view: "M2.5 3h11v10h-11zM2.5 6.5h11M5 9.5c1-1.4 2-2 3-2s2 .6 3 2c-1 1.4-2 2-3 2s-2-.6-3-2z",
    column: "M5 2.5h6v11H5zM5 6h6M5 9.5h6",
    key: "M10 2.5a3.5 3.5 0 1 1-2.9 5.4L2.5 12.5v1h2v-1.5H6V10.5h1.5l.5-.5A3.5 3.5 0 0 1 10 2.5zM10.5 5.5h.01",
    index: "M9 2L4 9h4l-1 5 5-7H8z",
    plus: "M8 3v10M3 8h10",
    minus: "M3 8h10",
    refresh: "M13 8a5 5 0 1 1-1.5-3.6M13 2.5v2.5h-2.5",
    play: "M5 3l8 5-8 5z",
    stop: "M4 4h8v8H4z",
    search: "M7 2.5a4.5 4.5 0 1 1 0 9 4.5 4.5 0 0 1 0-9zM10.3 10.3L13.5 13.5",
    history: "M2.5 8a5.5 5.5 0 1 0 1.6-3.9M2.5 2.5V5H5M8 5v3.2l2 1.3",
    lock: "M4 7.5h8v6H4zM5.5 7.5V5.5a2.5 2.5 0 0 1 5 0v2",
    x: "M4 4l8 8M12 4l-8 8",
    upload: "M8 11V3M5 6l3-3 3 3M3 11v2.5h10V11",
    download: "M8 3v8M5 8l3 3 3-3M3 11v2.5h10V11",
    trash: "M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 9h5.8l.6-9",
    check: "M3 8.5l3 3 7-7",
    undo: "M5 6.5H10a3 3 0 0 1 0 6H6M5 6.5l2.5-2.5M5 6.5L7.5 9",
    filter: "M2.5 3h11l-4.2 5v4.5l-2.6 1.2V8z",
    console: "M2.5 3h11v10h-11zM5 6.5l2 1.5-2 1.5M8.5 10h2.5",
    edit: "M10.5 2.5l3 3-7.5 7.5H3v-3z",
    copy: "M5.5 5.5h8v8h-8zM2.5 10.5v-8h8",
    prev: "M10 4L6 8l4 4",
    next: "M6 4l4 4-4 4",
    spark: "M8 2v3.5M8 10.5V14M2 8h3.5M10.5 8H14M4 4l2 2M10 10l2 2M12 4l-2 2M6 10l-2 2",
    keyboard: "M1.5 4.5h13v7h-13zM4 7h.01M6.5 7h.01M9 7h.01M11.5 7h.01M5 9.5h6",
    alert: "M8 2.5l6 10.5H2zM8 6.5v3M8 11.5h.01",
  };
</script>

<script lang="ts">
  let { name, size = 14, class: cls = "" }: { name: string; size?: number; class?: string } = $props();
</script>

<svg
  class={cls}
  width={size}
  height={size}
  viewBox="0 0 16 16"
  fill="none"
  stroke="currentColor"
  stroke-width="1.3"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
>
  <path d={PATHS[name] ?? ""} />
</svg>

<style>
  svg {
    flex: none;
    display: block;
  }
</style>
