// Explorer tree defaults: which database and schema to open when a connection opens.

import type { Engine } from "./types";

/** The database to expand under a connection: the configured one, else the only one. */
export function defaultDatabase(databases: string[], configured: string): string | null {
  if (configured && databases.includes(configured)) return configured;
  return databases.length === 1 ? databases[0] : null;
}

/**
 * The schema to expand and select once the database is open: `public` on PostgreSQL and
 * CockroachDB, the configured database on MySQL (its schemas are its databases), else the
 * only schema shown.
 */
export function defaultSchema(schemas: string[], engine: Engine, configured: string): string | null {
  const preferred = engine === "mysql" ? configured : "public";
  if (preferred && schemas.includes(preferred)) return preferred;
  return schemas.length === 1 ? schemas[0] : null;
}
