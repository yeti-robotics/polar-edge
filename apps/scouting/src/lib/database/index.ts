import { drizzle } from "drizzle-orm/node-postgres";
import { Pool } from "pg";
import * as schema from "./schema";

const pool = new Pool({
  connectionString: process.env.DATABASE_URL,
});

const db = drizzle({
  client: pool,
  schema,
});

// Team pages can arrive as a burst across many distinct teams. Keep their
// expensive work on one backend, without consuming the general application's
// pool or letting PostgreSQL parallel workers occupy both droplet CPUs.
const analysisPool = new Pool({
  connectionString: process.env.DATABASE_URL,
  max: 1,
  connectionTimeoutMillis: 15_000,
  statement_timeout: 10_000,
  options: "-c max_parallel_workers_per_gather=0 -c jit=off",
  application_name: "scouting-analysis",
});
const analysisDb = drizzle({ client: analysisPool, schema });

export { db, analysisDb };
