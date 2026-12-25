// Mirrors of the Rust core's JSON shapes (crates/quietdb-core/src/model.rs).

export type Engine = "postgres" | "cockroach" | "mysql";
export type SslMode = "disable" | "require" | "verify-full";
export type Dialect = "postgres" | "mysql";
export type ValueKind = "number" | "bool" | "text" | "json" | "temporal" | "binary" | "other";

export interface ConnectionConfig {
  id: string;
  name: string;
  engine: Engine;
  host: string;
  port: number;
  user: string;
  database: string;
  sslMode: SslMode;
  readOnly: boolean;
  color: string | null;
  showSystemSchemas: boolean;
  /** List every database (MySQL: schema) even when `database` is set. */
  showAllDatabases: boolean;
}

export type Value = string | null;
export type Row = Value[];

export interface ColumnSource {
  schema: string;
  table: string;
  column: string;
}

export interface ColumnMeta {
  name: string;
  typeName: string;
  kind: ValueKind;
  source?: ColumnSource;
}

export interface TableRef {
  schema: string;
  table: string;
}

export interface EditTarget {
  table: TableRef;
  keyColumns: number[];
  columnTargets: (string | null)[];
}

export interface StatementResult {
  sql: string;
  columns: ColumnMeta[];
  rows: Row[];
  truncated: boolean;
  affected: number | null;
  elapsedMs: number;
  /** Read-only statement: safe to run again to fetch more rows. */
  rerunnable: boolean;
  editTarget?: EditTarget;
  notEditableReason?: string;
}

export interface AppError {
  kind: "db" | "invalid" | "not_found" | "read_only" | "cancelled" | "io" | "keychain" | "transport";
  message: string;
}

export interface RunOutcome {
  results: StatementResult[];
  error?: AppError;
  errorIndex?: number;
}

export interface SchemaInfo {
  name: string;
  system: boolean;
}

export type TableKind = "table" | "view";

export interface TableInfo {
  name: string;
  kind: TableKind;
}

export interface ColumnInfo {
  name: string;
  typeName: string;
  nullable: boolean;
  default: string | null;
  pkPosition: number | null;
}

export interface IndexInfo {
  name: string;
  columns: string[];
  unique: boolean;
  primary: boolean;
}

export interface CatalogEntry {
  schema: string;
  table: string;
  kind: TableKind;
  columns: { name: string; typeName: string }[];
}

export interface CellChange {
  column: number;
  value: Value;
}

export type RowEdit =
  | { kind: "update"; original: Row; changes: CellChange[] }
  | { kind: "insert"; values: CellChange[] }
  | { kind: "delete"; original: Row };

export interface GeneratedStatement {
  sql: string;
  expectRows: number | null;
}

export type Format = "tsv" | "csv" | "json" | "sql" | "markdown";

export interface FormatOptions {
  format: Format;
  header?: boolean;
  table?: string | null;
  dialect?: Dialect;
}

/** Why something failed, as the core's diagnostics name it (crates/quietdb-core/src/diag.rs). */
export interface Problem {
  code: string;
  /** The cause in plain words. */
  cause: string;
  /** What to try next. */
  hint: string;
  stage: "check" | "connect" | "run";
  /** The error, secrets masked. */
  error: string;
}

export interface HistoryEntry {
  at: number;
  connectionId: string;
  connectionName: string;
  database: string;
  sql: string;
  elapsedMs: number;
  ok: boolean;
  rows: number | null;
  problem?: Problem;
}

export interface CsvPreview {
  headers: string[];
  rows: string[][];
}

export interface ImportReport {
  rowsRead: number;
  rowsLoaded: number;
  committed: boolean;
  errors: { line: number; message: string }[];
  moreErrors: number;
}

export interface JobStatus<T = unknown> {
  state: "running" | "done" | "failed" | "cancelled";
  rows: number;
  result?: T;
  error?: AppError;
}

export function dialectOf(engine: Engine): Dialect {
  return engine === "mysql" ? "mysql" : "postgres";
}

export const ENGINE_LABEL: Record<Engine, string> = {
  postgres: "PostgreSQL",
  cockroach: "CockroachDB",
  mysql: "MySQL",
};

export const DEFAULT_PORT: Record<Engine, number> = {
  postgres: 5432,
  cockroach: 26257,
  mysql: 3306,
};

export const COLORS = ["red", "orange", "yellow", "green", "blue", "purple"] as const;

export type ChartKind = "bar" | "line" | "number" | "table";

/** What the AI proposes for the aggregation; checked against the real columns before drawing. */
export interface ChartSuggestion {
  type: ChartKind;
  x: string;
  y: string[];
  title: string;
}

export interface AskAnswer {
  /** "fix": the input was a SQL query with a mistake and `query` is the corrected one. */
  kind: "question" | "fix";
  /** False when the open database lacks the tables the question needs; the SQL is then empty. */
  answerable: boolean;
  missing: string;
  where_to_look: string;
  explanation: string;
  query: string;
  aggregation: string;
  chart: ChartSuggestion;
}

export interface AskJobResult {
  answer: AskAnswer;
  model: string;
  tables: number;
  sampledColumns: number;
  elapsedMs: number;
}

export interface AskContext {
  text: string;
  path: string;
  edited: boolean;
}
