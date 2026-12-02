import "server-only";

import { and, desc, eq, exists, isNotNull, isNull, ne, or, sql } from "drizzle-orm";
import { cache } from "react";
import { analysisDb } from "@/lib/database";
import {
  cycle,
  event,
  match,
  member,
  standForm,
  teamEventCopr,
  teamMatch,
  user,
  vStandFormExpected,
  vTeamGoblinMatch,
  vTeamMatchConsensus,
  vTeamRpMagicMatch,
} from "@/lib/database/schema";

export type TeamKeyMetrics = {
  avgAutoPoints: number;
  avgTeleopPoints: number;
  autoFuelIsEstimated: boolean;
  teleopFuelIsEstimated: boolean;
  avgClimbPoints: number;
  avgAutoClimbPoints: number;
  avgTeleopClimbPoints: number;
  avgClank: number;
  avgRpMagic: number;
  avgGoblin: number;
  avgUptimePct: number;
  avgDowntimeSeconds: number;
  totalMatchesScouted: number;
  brokeCount: number;
};

type TeamAnalysisScope = {
  organizationId?: string | null;
  eventId?: string | null;
};

function teamMatchScope(teamNumber: number, eventId?: string | null) {
  return and(
    eq(teamMatch.teamNumber, teamNumber),
    eventId ? eq(teamMatch.eventId, eventId) : undefined
  );
}

function organizationFormScope(organizationId?: string | null) {
  if (!organizationId) return undefined;

  return exists(
    analysisDb
      .select({ one: sql<number>`1` })
      .from(member)
      .where(and(eq(member.id, standForm.scoutMemberId), eq(member.organizationId, organizationId)))
  );
}

export async function getTeamKeyMetrics(
  teamNumber: number,
  opts: TeamAnalysisScope
): Promise<TeamKeyMetrics | null> {
  return getTeamKeyMetricsForScope(teamNumber, opts.organizationId ?? null, opts.eventId ?? null);
}

// React caches by argument identity: normalize scope to primitives so independently
// rendered sections share one promise without crossing request or organization boundaries.
const getTeamKeyMetricsForScope = cache(
  async (
    teamNumber: number,
    organizationId: string | null,
    eventId: string | null
  ): Promise<TeamKeyMetrics | null> => {
    const teamWhere = teamMatchScope(teamNumber, eventId);
    const expected = analysisDb
      .select()
      .from(vStandFormExpected)
      .where(eq(vStandFormExpected.standFormId, standForm.id))
      .limit(1)
      .as("form_expected");
    const consensus = analysisDb
      .select()
      .from(vTeamMatchConsensus)
      .where(eq(vTeamMatchConsensus.teamMatchId, teamMatch.id))
      .limit(1)
      .as("match_consensus");
    const rp = analysisDb
      .select()
      .from(vTeamRpMagicMatch)
      .where(
        and(
          eq(vTeamRpMagicMatch.matchId, teamMatch.matchId),
          eq(vTeamRpMagicMatch.teamNumber, teamMatch.teamNumber)
        )
      )
      .limit(1)
      .as("match_rp");
    const goblin = analysisDb
      .select()
      .from(vTeamGoblinMatch)
      .where(
        and(
          eq(vTeamGoblinMatch.matchId, teamMatch.matchId),
          eq(vTeamGoblinMatch.teamNumber, teamMatch.teamNumber)
        )
      )
      .limit(1)
      .as("match_goblin");
    const formScope = organizationFormScope(organizationId);

    // Subquery: distinct teamMatchIds that have at least one stand form
    const sfExistsSub = analysisDb
      .select({ teamMatchId: standForm.teamMatchId })
      .from(standForm)
      .where(and(isNull(standForm.deletedAt), formScope))
      .groupBy(standForm.teamMatchId)
      .as("sf_exists");

    // Subquery: distinct teamMatchIds where any stand form had oof time > 0
    const sfOofSub = analysisDb
      .select({ teamMatchId: standForm.teamMatchId })
      .from(standForm)
      .where(and(isNull(standForm.deletedAt), sql`${standForm.oofTimeSeconds} > 0`, formScope))
      .groupBy(standForm.teamMatchId)
      .as("sf_oof");

    // Reduce multiple scout observations to one value per match before averaging across matches.
    // This prevents matches with more submitted forms from carrying extra weight.
    const perMatchFuel = analysisDb
      .select({
        teamMatchId: teamMatch.id,
        autoPoints:
          sql<number>`percentile_cont(0.5) within group (order by ${expected.expFuelAuto}::numeric)`.as(
            "auto_points"
          ),
        teleopPoints:
          sql<number>`percentile_cont(0.5) within group (order by ${expected.expFuelTeleop}::numeric)`.as(
            "teleop_points"
          ),
        autoFuelIsEstimated: sql<boolean>`bool_or(${expected.expFuelAutoIsEstimated})`.as(
          "auto_fuel_is_estimated"
        ),
        teleopFuelIsEstimated: sql<boolean>`bool_or(${expected.expFuelTeleopIsEstimated})`.as(
          "teleop_fuel_is_estimated"
        ),
      })
      .from(teamMatch)
      .innerJoin(
        standForm,
        and(eq(standForm.teamMatchId, teamMatch.id), isNull(standForm.deletedAt))
      )
      .innerJoinLateral(expected, sql`true`)
      .where(and(teamWhere, formScope))
      .groupBy(teamMatch.id)
      .as("per_match_fuel");

    const [fuelStats, formStats, matchStats] = await Promise.all([
      // COPR-first fuel averages with manual fallback, weighted once per match.
      analysisDb
        .select({
          avgAutoPoints: sql<number>`avg(${perMatchFuel.autoPoints})`,
          avgTeleopPoints: sql<number>`avg(${perMatchFuel.teleopPoints})`,
          autoFuelIsEstimated: sql<boolean>`bool_or(${perMatchFuel.autoFuelIsEstimated})`,
          teleopFuelIsEstimated: sql<boolean>`bool_or(${perMatchFuel.teleopFuelIsEstimated})`,
        })
        .from(perMatchFuel),

      // Per stand-form: uptime, downtime
      analysisDb
        .select({
          avgUptimePct: sql<number>`avg((150.0 - least(${standForm.oofTimeSeconds}, 150)) / 150.0 * 100)`,
          avgDowntimeSeconds: sql<number>`avg(${standForm.oofTimeSeconds}::numeric)`,
        })
        .from(teamMatch)
        .innerJoin(
          standForm,
          and(eq(standForm.teamMatchId, teamMatch.id), isNull(standForm.deletedAt))
        )
        .where(and(teamWhere, formScope)),

      // Per match: climb pts, total scouted matches, broke count
      analysisDb
        .select({
          avgClimbPoints: sql<number>`avg(coalesce(${consensus.pureClimbTotal}, 0))`,
          avgAutoClimbPoints: sql<number>`avg(coalesce(${consensus.pureClimbAuto}, 0))`,
          avgTeleopClimbPoints: sql<number>`avg(coalesce(${consensus.pureClimbTeleop}, 0))`,
          avgClank: sql<number>`avg(coalesce(${consensus.clank}, 0))`,
          avgRpMagic: sql<number>`avg(coalesce(${rp.rpmagicTotal}, 0))`,
          avgGoblin: sql<number>`avg(${goblin.goblinTeamMatch})`,
          totalMatchesScouted: sql<number>`count(*)::int`,
          brokeCount: sql<number>`count(case when sf_oof.team_match_id is not null then 1 end)::int`,
        })
        .from(teamMatch)
        .innerJoin(sfExistsSub, eq(sfExistsSub.teamMatchId, teamMatch.id))
        // Each match needs only its six alliance slots. LIMIT 1 preserves the
        // unique view keys and prevents a planner rewrite into season-wide work.
        .leftJoinLateral(consensus, sql`true`)
        .leftJoinLateral(rp, sql`true`)
        .leftJoinLateral(goblin, sql`true`)
        .leftJoin(sfOofSub, eq(sfOofSub.teamMatchId, teamMatch.id))
        .where(teamWhere),
    ]);

    const m = matchStats[0];
    if (!m || Number(m.totalMatchesScouted) === 0) return null;

    const fuel = fuelStats[0];
    const f = formStats[0];
    if (!f) return null;
    return {
      avgAutoPoints: Math.round(Number(fuel?.avgAutoPoints ?? 0) * 10) / 10,
      avgTeleopPoints: Math.round(Number(fuel?.avgTeleopPoints ?? 0) * 10) / 10,
      autoFuelIsEstimated: fuel?.autoFuelIsEstimated ?? false,
      teleopFuelIsEstimated: fuel?.teleopFuelIsEstimated ?? false,
      avgClimbPoints: Math.round(Number(m.avgClimbPoints) * 10) / 10,
      avgAutoClimbPoints: Math.round(Number(m.avgAutoClimbPoints) * 10) / 10,
      avgTeleopClimbPoints: Math.round(Number(m.avgTeleopClimbPoints) * 10) / 10,
      avgClank: Math.round(Number(m.avgClank) * 10) / 10,
      avgRpMagic: Math.round(Number(m.avgRpMagic) * 1000) / 1000,
      avgGoblin: Math.round(Number(m.avgGoblin) * 10) / 10,
      avgUptimePct: Math.round(Number(f.avgUptimePct) * 10) / 10,
      avgDowntimeSeconds: Math.round(Number(f.avgDowntimeSeconds) * 10) / 10,
      totalMatchesScouted: Number(m.totalMatchesScouted),
      brokeCount: Number(m.brokeCount),
    };
  }
);

export type BpsEstimate = {
  bps: number;
  isEstimated: boolean;
  totalFuelPerMatch: number;
  avgShootingTimePerMatch: number;
};

export async function getTeamBpsEstimate(
  teamNumber: number,
  opts: TeamAnalysisScope
): Promise<BpsEstimate | null> {
  const { organizationId, eventId } = opts;
  const teamWhere = teamMatchScope(teamNumber, eventId);
  const expected = analysisDb
    .select()
    .from(vStandFormExpected)
    .where(eq(vStandFormExpected.standFormId, standForm.id))
    .limit(1)
    .as("form_expected");
  const formScope = organizationFormScope(organizationId);

  // Step 1: Per stand_form total dump duration (one row per form)
  // Alias teamMatchId/eventId explicitly to avoid column name collision (both tables have "id")
  const perFormDuration = analysisDb
    .select({
      standFormId: standForm.id,
      teamMatchId: sql<number>`${teamMatch.id}`.as("team_match_id"),
      eventId: sql<string>`${teamMatch.eventId}`.as("evt_id"),
      totalDumpDuration: sql<number>`sum(${cycle.dumpDuration}::numeric)`.as("total_dump_duration"),
      totalFuel: expected.expFuelActive,
      fuelIsEstimated: expected.expFuelActiveIsEstimated,
    })
    .from(cycle)
    .innerJoin(standForm, and(eq(standForm.id, cycle.standFormId), isNull(standForm.deletedAt)))
    .innerJoin(teamMatch, eq(teamMatch.id, standForm.teamMatchId))
    .innerJoinLateral(expected, sql`true`)
    .leftJoin(
      teamEventCopr,
      and(
        eq(teamEventCopr.eventId, teamMatch.eventId),
        eq(teamEventCopr.teamNumber, teamMatch.teamNumber)
      )
    )
    // Unknown fuel is not an observed zero. Keep duration and fuel populations aligned.
    .where(
      and(
        teamWhere,
        formScope,
        or(isNotNull(teamEventCopr.id), eq(expected.expFuelActiveIsEstimated, true))
      )
    )
    .groupBy(
      standForm.id,
      teamMatch.id,
      teamMatch.eventId,
      expected.expFuelActive,
      expected.expFuelActiveIsEstimated
    )
    .as("per_form_dur");

  // Step 2: Per team_match median across forms (consensus), then avg across matches
  const perMatchConsensus = analysisDb
    .select({
      teamMatchId: perFormDuration.teamMatchId,
      eventId: perFormDuration.eventId,
      consensusDuration:
        sql<number>`percentile_cont(0.5) within group (order by ${perFormDuration.totalDumpDuration})`.as(
          "consensus_duration"
        ),
      consensusFuel:
        sql<number>`percentile_cont(0.5) within group (order by ${perFormDuration.totalFuel})`.as(
          "consensus_fuel"
        ),
      fuelIsEstimated: sql<boolean>`bool_or(${perFormDuration.fuelIsEstimated})`.as(
        "fuel_is_estimated"
      ),
    })
    .from(perFormDuration)
    .groupBy(perFormDuration.teamMatchId, perFormDuration.eventId)
    .as("per_match_consensus");

  const rows = await analysisDb
    .select({
      avgDumpDurationPerMatch: sql<number>`avg(${perMatchConsensus.consensusDuration})`,
      avgTotalFuelCount: sql<number>`avg(${perMatchConsensus.consensusFuel})`,
      fuelIsEstimated: sql<boolean>`bool_or(${perMatchConsensus.fuelIsEstimated})`,
    })
    .from(perMatchConsensus);

  const row = rows[0];
  if (!row) return null;

  const avgDuration = Number(row.avgDumpDurationPerMatch);
  const avgFuel = Number(row.avgTotalFuelCount);

  if (!avgDuration || avgDuration <= 0 || row.avgTotalFuelCount == null) return null;

  return {
    bps: Math.round((avgFuel / avgDuration) * 100) / 100,
    isEstimated: row.fuelIsEstimated ?? false,
    totalFuelPerMatch: Math.round(avgFuel * 10) / 10,
    avgShootingTimePerMatch: Math.round(avgDuration * 10) / 10,
  };
}

export type CycleTimeseriesPoint = {
  eventCode: string;
  matchNumber: number;
  matchType: string;
  autoCycleCount: number;
  teleopCycleCount: number;
  autoShootingTime: number;
  teleopShootingTime: number;
  medianDumpDuration: number;
};

export async function getTeamCycleTimeseries(
  teamNumber: number,
  opts: TeamAnalysisScope
): Promise<CycleTimeseriesPoint[]> {
  const { organizationId, eventId } = opts;
  const teamWhere = teamMatchScope(teamNumber, eventId);
  const formScope = organizationFormScope(organizationId);

  // Step 1: Aggregate per stand_form (one row per form per match)
  // Alias teamMatchId explicitly to avoid column name collision with standForm.id
  const perForm = analysisDb
    .select({
      standFormId: standForm.id,
      teamMatchId: sql<number>`${teamMatch.id}`.as("team_match_id"),
      eventCode: event.eventCode,
      eventStartDate: event.startDate,
      matchNumber: match.matchNumber,
      matchType: match.matchType,
      autoCycleCount: sql<number>`count(*) filter (where ${cycle.phase} = 'auto')`.as(
        "auto_cycle_count"
      ),
      teleopCycleCount: sql<number>`count(*) filter (where ${cycle.phase} = 'teleop')`.as(
        "teleop_cycle_count"
      ),
      autoShootingTime:
        sql<number>`coalesce(sum(${cycle.dumpDuration}::numeric) filter (where ${cycle.phase} = 'auto'), 0)`.as(
          "auto_shooting_time"
        ),
      teleopShootingTime:
        sql<number>`coalesce(sum(${cycle.dumpDuration}::numeric) filter (where ${cycle.phase} = 'teleop'), 0)`.as(
          "teleop_shooting_time"
        ),
      medianDumpDuration:
        sql<number>`percentile_cont(0.5) within group (order by ${cycle.dumpDuration}::numeric)`.as(
          "median_dump_duration"
        ),
    })
    .from(cycle)
    .innerJoin(standForm, and(eq(standForm.id, cycle.standFormId), isNull(standForm.deletedAt)))
    .innerJoin(teamMatch, eq(teamMatch.id, standForm.teamMatchId))
    .innerJoin(match, eq(match.id, teamMatch.matchId))
    .innerJoin(event, eq(event.id, teamMatch.eventId))
    .where(and(teamWhere, formScope))
    .groupBy(
      standForm.id,
      teamMatch.id,
      event.eventCode,
      event.startDate,
      match.matchNumber,
      match.matchType
    )
    .as("per_form");

  // Step 2: Consensus (median) across forms per team_match
  const rows = await analysisDb
    .select({
      eventCode: perForm.eventCode,
      matchNumber: perForm.matchNumber,
      matchType: perForm.matchType,
      autoCycleCount: sql<number>`percentile_cont(0.5) within group (order by ${perForm.autoCycleCount})`,
      teleopCycleCount: sql<number>`percentile_cont(0.5) within group (order by ${perForm.teleopCycleCount})`,
      autoShootingTime: sql<number>`percentile_cont(0.5) within group (order by ${perForm.autoShootingTime})`,
      teleopShootingTime: sql<number>`percentile_cont(0.5) within group (order by ${perForm.teleopShootingTime})`,
      medianDumpDuration: sql<number>`percentile_cont(0.5) within group (order by ${perForm.medianDumpDuration})`,
    })
    .from(perForm)
    .groupBy(
      perForm.teamMatchId,
      perForm.eventCode,
      perForm.eventStartDate,
      perForm.matchNumber,
      perForm.matchType
    )
    .orderBy(perForm.eventStartDate, perForm.matchNumber);

  return rows.map((r) => ({
    eventCode: r.eventCode,
    matchNumber: r.matchNumber,
    matchType: r.matchType,
    autoCycleCount: Number(r.autoCycleCount),
    teleopCycleCount: Number(r.teleopCycleCount),
    autoShootingTime: Math.round(Number(r.autoShootingTime) * 100) / 100,
    teleopShootingTime: Math.round(Number(r.teleopShootingTime) * 100) / 100,
    medianDumpDuration: Math.round(Number(r.medianDumpDuration) * 100) / 100,
  }));
}

export type TeamComment = {
  comment: string;
  scoutName: string | null;
};

export async function getTeamComments(
  teamNumber: number,
  opts: TeamAnalysisScope
): Promise<TeamComment[]> {
  const { organizationId, eventId } = opts;
  const teamWhere = teamMatchScope(teamNumber, eventId);
  const formScope = organizationFormScope(organizationId);

  const rows = await analysisDb
    .select({ comments: standForm.comments, scoutName: user.name })
    .from(teamMatch)
    .innerJoin(standForm, and(eq(standForm.teamMatchId, teamMatch.id), isNull(standForm.deletedAt)))
    .leftJoin(member, eq(member.id, standForm.scoutMemberId))
    .leftJoin(user, eq(user.id, member.userId))
    .where(and(teamWhere, formScope, ne(standForm.comments, "")))
    .orderBy(desc(standForm.createdAt));

  return rows.map((r) => ({ comment: r.comments, scoutName: r.scoutName }));
}
