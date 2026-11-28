import { execFileSync, spawn } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { sql } from "drizzle-orm";
import { expect, it, vi } from "vitest";
import { db } from "@/lib/database";
import {
  cycle,
  standForm,
  tbaMatchBreakdown,
  teamEventCopr,
  teamMatch,
} from "@/lib/database/schema";
import { aMatch, anEvent, anOrganization } from "@/test/factories";
import { getBaselineTeamKeyMetrics } from "@/test/fixtures/team-metrics-baseline";

vi.mock("server-only", () => ({}));

import { getTeamKeyMetrics } from "./team-queries";

// Opt in: starts a local Next server and crawls only its disposable database.
it.skipIf(!process.env.ANALYSIS_BENCHMARK)(
  "compares cold metrics and crawls 50 distinct local team pages",
  async () => {
    const events = [await anEvent(), await anEvent()];
    const orgs = [await anOrganization(), await anOrganization()];
    for (const event of events) {
      for (let round = 0; round < 6; round++) {
        for (let group = 0; group < 10; group++) {
          const t = 1000 + group * 6;
          await aMatch({
            eventId: event.id,
            matchNumber: round * 10 + group + 1,
            red: [t, t + 1, t + 2],
            blue: [t + 3, t + 4, t + 5],
            redScore: 150 + round,
            blueScore: 110 + group,
          });
        }
      }
      await db.insert(teamEventCopr).values(
        Array.from({ length: 30 }, (_, i) => ({
          eventId: event.id,
          teamNumber: 1000 + i,
          autoFuelCount: "5",
          teleopFuelCount: "40",
          endgameFuelCount: "0",
          totalFuelCount: "45",
        }))
      );
    }
    const slots = await db.select().from(teamMatch);
    await db.insert(tbaMatchBreakdown).values(
      slots.map((slot, i) => ({
        teamMatchId: slot.id,
        autoClimbLevel: i % 4,
        endgameClimbLevel: (i + 1) % 4,
      }))
    );
    const forms = await db
      .insert(standForm)
      .values(
        slots.flatMap((slot, i) =>
          orgs.map((org, o) => ({
            teamMatchId: slot.id,
            scoutMemberId: org.member.id,
            usesManualFuelEstimate: true,
            oofTimeSeconds: (i + o) % 20,
            comments: `Observation ${i} from scout ${o}`,
          }))
        )
      )
      .returning();
    for (let start = 0; start < forms.length; start += 100) {
      await db.insert(cycle).values(
        forms.slice(start, start + 100).flatMap((form) =>
          Array.from({ length: 8 }, (_, i) => ({
            standFormId: form.id,
            phase: i < 2 ? ("auto" as const) : ("teleop" as const),
            cycleNumber: i + 1,
            bucket: i % 6,
            dumpDuration: String((i % 3) + 1),
          }))
        )
      );
    }
    const firstSlot = slots[0];
    const firstForm = forms[0];
    const firstOrg = orgs[0];
    if (!firstSlot || !firstForm || !firstOrg) throw new Error("Missing benchmark fixture");
    // Include deleted observations; they must never reappear in any shared view.
    await db.insert(standForm).values({
      teamMatchId: firstSlot.id,
      scoutMemberId: firstOrg.member.id,
      deletedAt: new Date(),
      oofTimeSeconds: 150,
    });
    await db.execute(sql`analyze`);
    const views = [
      "v_stand_form_expected",
      "v_team_match_consensus",
      "v_match_expected_totals",
      "v_team_goblin_match",
      "v_team_rpmagic_match",
      "v_team_clank",
    ];
    async function snapshot() {
      const result: Record<string, unknown> = {};
      for (const view of views)
        result[view] = (await db.execute(sql.raw(`select * from ${view} order by 1, 2`))).rows;
      return result;
    }
    await db.execute(sql`create extension if not exists pg_stat_statements`);
    async function resetQueryStats() {
      await db.execute(sql`select pg_stat_statements_reset()`);
    }
    async function queryStats() {
      return (
        await db.execute(sql`select calls, round(mean_exec_time::numeric, 3) as mean_ms,
        round(min_exec_time::numeric, 3) as min_ms, round(max_exec_time::numeric, 3) as max_ms,
        round(total_exec_time::numeric, 3) as total_ms, query
        from pg_stat_statements where query like 'select %'
        and query not like '%pg_stat_statements%' order by total_exec_time desc`)
      ).rows;
    }
    const before = JSON.parse(
      readFileSync("src/lib/database/drizzle/meta/0025_snapshot.json", "utf8")
    );
    const after = JSON.parse(
      readFileSync("src/lib/database/drizzle/meta/0026_snapshot.json", "utf8")
    );
    async function install(snapshot: typeof before) {
      for (const name of [
        "v_stand_form_expected",
        "v_team_match_consensus",
        "v_match_expected_totals",
        "v_team_clank",
        "v_team_rpmagic_match",
      ]) {
        await db.execute(
          sql.raw(
            `create or replace view ${name} as ${snapshot.views[`public.${name}`].definition}`
          )
        );
      }
    }
    const databasePort = new URL(process.env.DATABASE_URL ?? "").port;
    const containerId = execFileSync(
      "docker",
      ["ps", "--filter", `publish=${databasePort}`, "--format", "{{.ID}}"],
      { encoding: "utf8" }
    ).trim();
    function resources() {
      return execFileSync(
        "docker",
        [
          "exec",
          containerId,
          "sh",
          "-c",
          "cat /sys/fs/cgroup/cpu.stat /sys/fs/cgroup/memory.peak /sys/fs/cgroup/memory.current",
        ],
        { encoding: "utf8" }
      );
    }
    const report: Record<string, unknown> = {
      fixture: {
        teams: 60,
        events: 2,
        matches: 120,
        forms: forms.length,
        cycles: forms.length * 8,
      },
    };
    const teams = Array.from({ length: 50 }, (_, i) => i + 1000);
    async function crawlMetrics(copies: number, getMetrics = getTeamKeyMetrics) {
      const times: number[] = [];
      const results: unknown[] = [];
      const start = performance.now();
      let next = 0;
      await Promise.all(
        Array.from({ length: 4 }, async () => {
          while (next < teams.length) {
            const i = next++;
            const started = performance.now();
            const team = teams[i];
            if (team === undefined) throw new Error("Missing team");
            for (let c = 0; c < copies; c++) results[i] = await getMetrics(team, {});
            times.push(performance.now() - started);
          }
        })
      );
      times.sort((a, b) => a - b);
      return {
        wallMs: performance.now() - start,
        p50Ms: times[24],
        p95Ms: times[47],
        queries: 50 * copies * 3,
        results,
      };
    }
    try {
      await install(before);
      const expected = await snapshot();
      await resetQueryStats();
      report.beforeResourceStart = resources();
      const old = await crawlMetrics(4, getBaselineTeamKeyMetrics);
      report.beforeResourceEnd = resources();
      report.beforeQueryStats = await queryStats();
      report.before = { ...old, results: undefined };
      await install(after);
      expect(await snapshot()).toEqual(expected);
      await resetQueryStats();
      report.afterResourceStart = resources();
      const current = await crawlMetrics(1);
      report.afterResourceEnd = resources();
      report.afterQueryStats = await queryStats();
      expect(current.results).toEqual(old.results);
      report.after = { ...current, results: undefined };
      // No persistent metrics cache: these calls also verify event/org isolation and read-after-write.
      const scoped = await getTeamKeyMetrics(1040, {
        organizationId: orgs[0]?.organization.id,
        eventId: events[0]?.id,
      });
      expect(scoped?.totalMatchesScouted).toBe(6);
      const otherEvent = await getTeamKeyMetrics(1040, { eventId: events[1]?.id });
      expect(otherEvent?.totalMatchesScouted).toBe(6);
      await db
        .update(standForm)
        .set({ oofTimeSeconds: 100 })
        .where(sql`${standForm.id} = ${firstForm.id}`);
      expect(await getTeamKeyMetrics(firstSlot.teamNumber, {})).not.toEqual(
        current.results[firstSlot.teamNumber - 1000]
      );
      const plan = await db.execute(
        sql`explain (analyze, buffers, format json) select * from v_team_rpmagic_match where team_number = 1000`
      );
      report.rpPlan = plan.rows;
      if (process.env.ANALYSIS_HTTP) {
        const port = 3197;
        let logs = "";
        const server = spawn(
          process.execPath,
          [
            "node_modules/next/dist/bin/next",
            process.env.ANALYSIS_HTTP === "production" ? "start" : "dev",
            "--port",
            String(port),
          ],
          {
            env: {
              ...process.env,
              DATABASE_URL: process.env.DATABASE_URL,
              NEXT_TELEMETRY_DISABLED: "1",
              BETTER_AUTH_URL: `http://localhost:${port}`,
            },
            stdio: ["ignore", "pipe", "pipe"],
          }
        );
        let peakRssKiB = 0;
        let serverCpuSeconds = 0;
        const sampler = setInterval(() => {
          const rows = execFileSync("ps", ["-axo", "pid=,ppid=,rss=,time="], { encoding: "utf8" })
            .trim()
            .split("\n")
            .map((row) => row.trim().split(/\s+/));
          const pids = new Set([server.pid]);
          for (let pass = 0; pass < 4; pass++) {
            for (const row of rows) if (pids.has(Number(row[1]))) pids.add(Number(row[0]));
          }
          let rss = 0;
          let cpu = 0;
          for (const row of rows) {
            if (!pids.has(Number(row[0]))) continue;
            rss += Number(row[2]);
            const parts = (row[3] ?? "0").split(":").map(Number);
            cpu += parts.reduce((total, part) => total * 60 + part, 0);
          }
          peakRssKiB = Math.max(peakRssKiB, rss);
          serverCpuSeconds = Math.max(serverCpuSeconds, cpu);
        }, 500);
        server.stdout.on("data", (data) => {
          logs += data;
        });
        server.stderr.on("data", (data) => {
          logs += data;
        });
        try {
          report.httpResourceStart = resources();
          let ready = false;
          for (let i = 0; i < 120; i++) {
            if (server.exitCode !== null) throw new Error(logs);
            try {
              const res = await fetch(`http://localhost:${port}/robots.txt`);
              ready = res.ok;
            } catch {}
            if (ready) break;
            await delay(500);
          }
          expect(ready, logs).toBe(true);
          const robots = await (await fetch(`http://localhost:${port}/robots.txt`)).text();
          expect(robots).toContain("Disallow: /analysis");
          await resetQueryStats();
          let next = 0;
          const latencies: number[] = [];
          const started = performance.now();
          await Promise.all(
            Array.from({ length: 4 }, async () => {
              while (next < teams.length) {
                const team = teams[next++];
                if (team === undefined) throw new Error("Missing team");
                const start = performance.now();
                const res = await fetch(`http://localhost:${port}/analysis/teams/${team}`);
                const body = await res.text();
                expect(res.status, body.slice(-2000)).toBe(200);
                expect(body).not.toContain("AI-generated analysis");
                expect(body).toContain(`Observation`);
                expect(body).not.toContain('"digest":');
                latencies.push(performance.now() - start);
              }
            })
          );
          latencies.sort((a, b) => a - b);
          report.http = {
            wallMs: performance.now() - started,
            p50Ms: latencies[24],
            p95Ms: latencies[47],
            concurrency: 4,
            pages: 50,
            mode:
              process.env.ANALYSIS_HTTP === "production"
                ? "next start, fresh server with no metrics cache"
                : "next dev, first route compile included",
          };
          report.httpResourceEnd = resources();
          report.httpQueryStats = await queryStats();
          report.docker = execFileSync(
            "docker",
            ["stats", "--no-stream", "--format", "{{json .}}"],
            { encoding: "utf8" }
          )
            .split("\n")
            .filter(Boolean);
        } finally {
          clearInterval(sampler);
          report.nextResources = {
            peakRssKiB,
            serverCpuSeconds,
            includes: "Next server process tree; compiler also included in dev mode",
          };
          server.kill("SIGTERM");
          writeFileSync("/tmp/scouting-analysis-next.log", logs);
        }
      }
    } finally {
      await install(after);
      writeFileSync("/tmp/scouting-analysis-benchmark.json", JSON.stringify(report, null, 2));
      const summary = { ...report, rpPlan: undefined };
      writeFileSync("/tmp/scouting-analysis-summary.json", JSON.stringify(summary, null, 2));
      console.log(JSON.stringify({ ...report, rpPlan: undefined }, null, 2));
    }
  },
  600_000
);
