import "reflect-metadata";
import { performance } from "node:perf_hooks";

import { PrismaPg } from "@prisma/adapter-pg";
import { PrismaClient } from "./generated/prisma/client";
import { Pool } from "pg";
import { drizzle } from "drizzle-orm/node-postgres";
import { eq, like, count } from "drizzle-orm";
import { pgTable, serial, text, timestamp } from "drizzle-orm/pg-core";
import knex from "knex";
import { DataSource, EntitySchema } from "typeorm";

const URL =
  process.env.RUSMA_BENCH_PG_URL ??
  "postgresql://postgres:postgres@localhost:5433/rusma";
const ROWS = 10_000;
const SELECT_ITERATIONS = 10_000;
const FILTER_ITERATIONS = 1_000;
const COUNT_ITERATIONS = 1_000;
const INSERT_ROWS = 1_000;
const RUNS = 3;

const pool = new Pool({ connectionString: URL, max: 10 });
const prisma = new PrismaClient({
  adapter: new PrismaPg({ connectionString: URL }),
});
const drizzleDb = drizzle(pool);

const users = pgTable("User", {
  id: serial("id").primaryKey(),
  email: text("email").notNull().unique(),
  name: text("name"),
  createdAt: timestamp("createdAt", { withTimezone: true })
    .notNull()
    .defaultNow(),
});

const knexDb = knex({
  client: "pg",
  connection: URL,
  pool: { min: 0, max: 10 },
});

const UserEntity = new EntitySchema({
  name: "User",
  tableName: "User",
  columns: {
    id: { type: Number, primary: true, generated: true },
    email: { type: String, unique: true },
    name: { type: String, nullable: true },
    createdAt: {
      type: "timestamptz",
      name: "createdAt",
      createDate: true,
    },
  },
});

const dataSource = new DataSource({
  type: "postgres",
  url: URL,
  entities: [UserEntity],
  synchronize: false,
  extra: { max: 10 },
});

type Bench = {
  name: string;
  run: (iterations: number) => Promise<void>;
};

async function seed() {
  for (const statement of [
    'DROP TABLE IF EXISTS "User" CASCADE',
    'CREATE TABLE "User" ("id" SERIAL PRIMARY KEY, "email" TEXT NOT NULL UNIQUE, "name" TEXT, "createdAt" TIMESTAMPTZ NOT NULL DEFAULT now())',
    `INSERT INTO "User" ("id", "email", "name", "createdAt") SELECT g, 'user' || g || '@example.com', 'User ' || g, now() FROM generate_series(1, ${ROWS}) AS g`,
    `SELECT setval(pg_get_serial_sequence('"User"', 'id'), ${ROWS})`,
    'CREATE INDEX "User_email_idx" ON "User" ("email")',
  ]) {
    await pool.query(statement);
  }
}

async function cleanup() {
  await pool.query(`DELETE FROM "User" WHERE "email" LIKE 'bench_%'`);
}

async function measure(bench: Bench, iterations: number): Promise<number> {
  for (let index = 0; index < 100; index += 1) {
    await bench.run(index);
  }
  const runs: number[] = [];
  for (let run = 0; run < RUNS; run += 1) {
    const start = performance.now();
    for (let index = 0; index < iterations; index += 1) {
      await bench.run(index);
    }
    const elapsed = (performance.now() - start) / 1000;
    runs.push(iterations / elapsed);
  }
  runs.sort((left, right) => left - right);
  return runs[Math.floor(runs.length / 2)];
}

async function measureInsert(
  name: string,
  insert: (run: number) => Promise<void>,
): Promise<number> {
  await cleanup();
  await insert(99);
  await cleanup();
  const runs: number[] = [];
  for (let run = 0; run < RUNS; run += 1) {
    await cleanup();
    const start = performance.now();
    await insert(run);
    const elapsed = (performance.now() - start) / 1000;
    runs.push(INSERT_ROWS / elapsed);
  }
  await cleanup();
  runs.sort((left, right) => left - right);
  console.error(`  ${name} insert done`);
  return runs[Math.floor(runs.length / 2)];
}

async function main() {
  await seed();
  await dataSource.initialize();
  const repository = dataSource.getRepository("User");

  const select: Bench[] = [
    {
      name: "prisma",
      run: async (index) => {
        const id = (index % ROWS) + 1;
        await prisma.user.findUnique({ where: { id } });
      },
    },
    {
      name: "drizzle",
      run: async (index) => {
        const id = (index % ROWS) + 1;
        await drizzleDb.select().from(users).where(eq(users.id, id)).limit(1);
      },
    },
    {
      name: "knex",
      run: async (index) => {
        const id = (index % ROWS) + 1;
        await knexDb("User").where("id", id).first();
      },
    },
    {
      name: "typeorm",
      run: async (index) => {
        const id = (index % ROWS) + 1;
        await repository.findOneBy({ id });
      },
    },
    {
      name: "pg",
      run: async (index) => {
        const id = (index % ROWS) + 1;
        await pool.query(
          'SELECT "id", "email", "name", "createdAt" FROM "User" WHERE "id" = $1',
          [id],
        );
      },
    },
  ];

  const filter: Bench[] = [
    {
      name: "prisma",
      run: async () => {
        await prisma.user.findMany({
          where: { email: { startsWith: "user1" } },
          orderBy: { id: "asc" },
          take: 10,
        });
      },
    },
    {
      name: "drizzle",
      run: async () => {
        await drizzleDb
          .select()
          .from(users)
          .where(like(users.email, "user1%"))
          .orderBy(users.id)
          .limit(10);
      },
    },
    {
      name: "knex",
      run: async () => {
        await knexDb("User")
          .where("email", "like", "user1%")
          .orderBy("id")
          .limit(10);
      },
    },
    {
      name: "typeorm",
      run: async () => {
        await repository
          .createQueryBuilder("u")
          .where("u.email LIKE :email", { email: "user1%" })
          .orderBy("u.id", "ASC")
          .limit(10)
          .getMany();
      },
    },
    {
      name: "pg",
      run: async () => {
        await pool.query(
          'SELECT "id", "email", "name", "createdAt" FROM "User" WHERE "email" LIKE $1 ORDER BY "id" ASC LIMIT 10',
          ["user1%"],
        );
      },
    },
  ];

  const countBench: Bench[] = [
    {
      name: "prisma",
      run: async () => {
        await prisma.user.count();
      },
    },
    {
      name: "drizzle",
      run: async () => {
        await drizzleDb.select({ value: count() }).from(users);
      },
    },
    {
      name: "knex",
      run: async () => {
        await knexDb("User").count("* as count").first();
      },
    },
    {
      name: "typeorm",
      run: async () => {
        await repository.count();
      },
    },
    {
      name: "pg",
      run: async () => {
        await pool.query('SELECT COUNT(*)::int AS count FROM "User"');
      },
    },
  ];

  const results: Record<string, Record<string, number>> = {
    "select by id": {},
    "filter + limit 10": {},
    count: {},
    "insert 1000": {},
  };

  for (const bench of select) {
    results["select by id"][bench.name] = await measure(bench, SELECT_ITERATIONS);
  }
  for (const bench of filter) {
    results["filter + limit 10"][bench.name] = await measure(
      bench,
      FILTER_ITERATIONS,
    );
  }
  for (const bench of countBench) {
    results.count[bench.name] = await measure(bench, COUNT_ITERATIONS);
  }

  const inserters: Record<string, (run: number) => Promise<void>> = {
    prisma: async (run) => {
      await prisma.user.createMany({
        data: Array.from({ length: INSERT_ROWS }, (_, index) => ({
          email: `bench_prisma_${run}_${index}@example.com`,
          name: "Bench",
        })),
      });
    },
    drizzle: async (run) => {
      await drizzleDb.insert(users).values(
        Array.from({ length: INSERT_ROWS }, (_, index) => ({
          email: `bench_drizzle_${run}_${index}@example.com`,
          name: "Bench",
        })),
      );
    },
    knex: async (run) => {
      await knexDb("User").insert(
        Array.from({ length: INSERT_ROWS }, (_, index) => ({
          email: `bench_knex_${run}_${index}@example.com`,
          name: "Bench",
        })),
      );
    },
    typeorm: async (run) => {
      await repository.insert(
        Array.from({ length: INSERT_ROWS }, (_, index) => ({
          email: `bench_typeorm_${run}_${index}@example.com`,
          name: "Bench",
        })),
      );
    },
    pg: async (run) => {
      const emails = Array.from(
        { length: INSERT_ROWS },
        (_, index) => `bench_pg_${run}_${index}@example.com`,
      );
      const names = Array.from({ length: INSERT_ROWS }, () => "Bench");
      await pool.query(
        'INSERT INTO "User" ("email", "name") SELECT * FROM UNNEST($1::text[], $2::text[])',
        [emails, names],
      );
    },
  };

  for (const [name, insert] of Object.entries(inserters)) {
    results["insert 1000"][name] = await measureInsert(name, insert);
  }

  for (const [scenario, values] of Object.entries(results)) {
    console.log(`\n${scenario}`);
    for (const [name, value] of Object.entries(values)) {
      console.log(
        `  ${name.padEnd(10)} ${value.toFixed(0).padStart(9)} q/s  ${(1_000_000 / value).toFixed(1).padStart(7)} us`,
      );
    }
  }

  await prisma.$disconnect();
  await dataSource.destroy();
  await knexDb.destroy();
  await pool.end();
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
