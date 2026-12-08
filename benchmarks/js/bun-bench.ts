import { SQL } from "bun";

const URL =
  process.env.RUSMA_BENCH_PG_URL ??
  "postgresql://postgres:postgres@localhost:5433/rusma";
const ROWS = 10_000;
const SELECT_ITERATIONS = 10_000;
const FILTER_ITERATIONS = 1_000;
const COUNT_ITERATIONS = 1_000;
const INSERT_ROWS = 1_000;
const RUNS = 3;

const sql = new SQL(URL, { max: 10 });

async function seed() {
  for (const statement of [
    'DROP TABLE IF EXISTS "User" CASCADE',
    'CREATE TABLE "User" ("id" SERIAL PRIMARY KEY, "email" TEXT NOT NULL UNIQUE, "name" TEXT, "createdAt" TIMESTAMPTZ NOT NULL DEFAULT now())',
    `INSERT INTO "User" ("id", "email", "name", "createdAt") SELECT g, 'user' || g || '@example.com', 'User ' || g, now() FROM generate_series(1, ${ROWS}) AS g`,
    `SELECT setval(pg_get_serial_sequence('"User"', 'id'), ${ROWS})`,
    'CREATE INDEX "User_email_idx" ON "User" ("email")',
  ]) {
    await sql.unsafe(statement);
  }
}

async function cleanup() {
  await sql`DELETE FROM "User" WHERE "email" LIKE ${"bench_%"}`;
}

async function measure(iterations, run) {
  for (let index = 0; index < 100; index += 1) {
    await run(index);
  }
  const runs = [];
  for (let round = 0; round < RUNS; round += 1) {
    const start = performance.now();
    for (let index = 0; index < iterations; index += 1) {
      await run(index);
    }
    const elapsed = (performance.now() - start) / 1000;
    runs.push(iterations / elapsed);
  }
  runs.sort((left, right) => left - right);
  return runs[Math.floor(runs.length / 2)];
}

async function measureInsert(run) {
  await cleanup();
  await run(99);
  await cleanup();
  const runs = [];
  for (let round = 0; round < RUNS; round += 1) {
    await cleanup();
    const start = performance.now();
    await run(round);
    const elapsed = (performance.now() - start) / 1000;
    runs.push(INSERT_ROWS / elapsed);
  }
  await cleanup();
  runs.sort((left, right) => left - right);
  return runs[Math.floor(runs.length / 2)];
}

await seed();

const select = await measure(SELECT_ITERATIONS, async (index) => {
  const id = (index % ROWS) + 1;
  await sql`SELECT "id", "email", "name", "createdAt" FROM "User" WHERE "id" = ${id}`;
});

const filter = await measure(FILTER_ITERATIONS, async () => {
  await sql`SELECT "id", "email", "name", "createdAt" FROM "User" WHERE "email" LIKE ${"user1%"} ORDER BY "id" ASC LIMIT 10`;
});

const count = await measure(COUNT_ITERATIONS, async () => {
  await sql`SELECT COUNT(*)::int AS count FROM "User"`;
});

const insert = await measureInsert(async (round) => {
  const rows = Array.from({ length: INSERT_ROWS }, (_, index) => ({
    email: `bench_bun_${round}_${index}@example.com`,
    name: "Bench",
  }));
  await sql`INSERT INTO "User" ${sql(rows)}`;
});

console.log("scenario             bun.sql q/s      us");
for (const [name, value] of [
  ["select by id", select],
  ["filter + limit 10", filter],
  ["count", count],
  ["insert 1000", insert],
]) {
  console.log(
    `${name.padEnd(20)} ${value.toFixed(0).padStart(10)} ${(1_000_000 / value).toFixed(1).padStart(8)}`,
  );
}

await sql.close();
