// Benchmark reference from 18604383, before the crawler performance fix.
// Keep the original SQL shape to compare against future analysis changes.

import { and, eq, exists, isNull, sql } from "drizzle-orm";
import { analysisDb as db } from "@/lib/database";
import {
  member,
  standForm,
  teamMatch,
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
    db
      .select({ one: sql<number>`1` })
      .from(member)
      .where(and(eq(member.id, standForm.scoutMemberId), eq(member.organizationId, organizationId)))
  );
}

export async function getBaselineTeamKeyMetrics(
  teamNumber: number,
  opts: TeamAnalysisScope
): Promise<TeamKeyMetrics | null> {
  const { organizationId, eventId } = opts;
  const teamWhere = teamMatchScope(teamNumber, eventId);
  const formScope = organizationFormScope(organizationId);

  // Subquery: distinct teamMatchIds that have at least one stand form
  const sfExistsSub = db
    .select({ teamMatchId: standForm.teamMatchId })
    .from(standForm)
    .where(and(isNull(standForm.deletedAt), formScope))
    .groupBy(standForm.teamMatchId)
    .as("sf_exists");

  // Subquery: distinct teamMatchIds where any stand form had oof time > 0
  const sfOofSub = db
    .select({ teamMatchId: standForm.teamMatchId })
    .from(standForm)
    .where(and(isNull(standForm.deletedAt), sql`${standForm.oofTimeSeconds} > 0`, formScope))
    .groupBy(standForm.teamMatchId)
    .as("sf_oof");

  // Reduce multiple scout observations to one value per match before averaging across matches.
  // This prevents matches with more submitted forms from carrying extra weight.
  const perMatchFuel = db
    .select({
      teamMatchId: teamMatch.id,
      autoPoints:
        sql<number>`percentile_cont(0.5) within group (order by ${vStandFormExpected.expFuelAuto}::numeric)`.as(
          "auto_points"
        ),
      teleopPoints:
        sql<number>`percentile_cont(0.5) within group (order by ${vStandFormExpected.expFuelTeleop}::numeric)`.as(
          "teleop_points"
        ),
      autoFuelIsEstimated: sql<boolean>`bool_or(${vStandFormExpected.expFuelAutoIsEstimated})`.as(
        "auto_fuel_is_estimated"
      ),
      teleopFuelIsEstimated:
        sql<boolean>`bool_or(${vStandFormExpected.expFuelTeleopIsEstimated})`.as(
          "teleop_fuel_is_estimated"
        ),
    })
    .from(teamMatch)
    .innerJoin(standForm, and(eq(standForm.teamMatchId, teamMatch.id), isNull(standForm.deletedAt)))
    .innerJoin(vStandFormExpected, eq(vStandFormExpected.standFormId, standForm.id))
    .where(and(teamWhere, formScope))
    .groupBy(teamMatch.id)
    .as("per_match_fuel");

  const [fuelStats, formStats, matchStats] = await Promise.all([
    // COPR-first fuel averages with manual fallback, weighted once per match.
    db
      .select({
        avgAutoPoints: sql<number>`avg(${perMatchFuel.autoPoints})`,
        avgTeleopPoints: sql<number>`avg(${perMatchFuel.teleopPoints})`,
        autoFuelIsEstimated: sql<boolean>`bool_or(${perMatchFuel.autoFuelIsEstimated})`,
        teleopFuelIsEstimated: sql<boolean>`bool_or(${perMatchFuel.teleopFuelIsEstimated})`,
      })
      .from(perMatchFuel),

    // Per stand-form: uptime, downtime
    db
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
    db
      .select({
        avgClimbPoints: sql<number>`avg(coalesce(${vTeamMatchConsensus.pureClimbTotal}, 0))`,
        avgAutoClimbPoints: sql<number>`avg(coalesce(${vTeamMatchConsensus.pureClimbAuto}, 0))`,
        avgTeleopClimbPoints: sql<number>`avg(coalesce(${vTeamMatchConsensus.pureClimbTeleop}, 0))`,
        avgClank: sql<number>`avg(coalesce(${vTeamMatchConsensus.clank}, 0))`,
        avgRpMagic: sql<number>`avg(coalesce(${vTeamRpMagicMatch.rpmagicTotal}, 0))`,
        avgGoblin: sql<number>`avg(${vTeamGoblinMatch.goblinTeamMatch})`,
        totalMatchesScouted: sql<number>`count(*)::int`,
        brokeCount: sql<number>`count(case when sf_oof.team_match_id is not null then 1 end)::int`,
      })
      .from(teamMatch)
      .innerJoin(sfExistsSub, eq(sfExistsSub.teamMatchId, teamMatch.id))
      .leftJoin(vTeamMatchConsensus, eq(vTeamMatchConsensus.teamMatchId, teamMatch.id))
      .leftJoin(
        vTeamRpMagicMatch,
        and(
          eq(vTeamRpMagicMatch.matchId, teamMatch.matchId),
          eq(vTeamRpMagicMatch.teamNumber, teamMatch.teamNumber)
        )
      )
      .leftJoin(
        vTeamGoblinMatch,
        and(
          eq(vTeamGoblinMatch.matchId, teamMatch.matchId),
          eq(vTeamGoblinMatch.teamNumber, teamMatch.teamNumber)
        )
      )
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
