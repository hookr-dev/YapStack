// The slice of Node's built-in SQLite that tests use to run queries against a
// real database. The desktop package has no Node type declarations.
declare module "node:sqlite" {
  interface StatementSync {
    run(...params: unknown[]): { changes: number | bigint };
    all(...params: unknown[]): unknown[];
  }
  export class DatabaseSync {
    constructor(path: string);
    exec(sql: string): void;
    prepare(sql: string): StatementSync;
  }
}
