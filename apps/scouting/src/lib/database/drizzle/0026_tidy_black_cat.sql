CREATE INDEX "idx_team_match_team_event" ON "team_match" USING btree ("team_number","event_id");
--> statement-breakpoint
CREATE OR REPLACE VIEW public.v_stand_form_expected AS (
  select
    sf.id as stand_form_id,
    sf.team_match_id,

    -- A missing phase has no cycle aggregate; retain its available COPR count.
    coalesce(cf.fuel_auto, copr.auto_fuel_count, 0.0)
      + coalesce(cf.fuel_teleop, copr.teleop_fuel_count, 0.0) as exp_fuel_active,

    coalesce(cp.total_climb_pts, 0.0) as exp_tower,
    coalesce(cp.total_climb_pts, 0.0) as clank_match,

    coalesce(cp.pure_climb_total, 0.0) as pure_climb_total,
    coalesce(cp.pure_climb_auto,  0.0) as pure_climb_auto,
    coalesce(cp.pure_climb_teleop, 0.0) as pure_climb_teleop,

    coalesce(cf.cycles_count, 0)::int as cycles_count,
    coalesce(cf.fuel_auto, copr.auto_fuel_count, 0.0) as exp_fuel_auto,
    coalesce(cf.fuel_teleop, copr.teleop_fuel_count, 0.0) as exp_fuel_teleop,
    coalesce(cf.fuel_active_is_estimated, false) as exp_fuel_active_is_estimated,
    coalesce(cf.fuel_auto_is_estimated, false) as exp_fuel_auto_is_estimated,
    coalesce(cf.fuel_teleop_is_estimated, false) as exp_fuel_teleop_is_estimated
  from stand_form sf
  join team_match tm on tm.id = sf.team_match_id
  left join team_event_copr copr on copr.event_id = tm.event_id and copr.team_number = tm.team_number
  -- Correlate aggregates before reading cycles, so a team lookup never aggregates
  -- the entire season. Keep the original per-cycle arithmetic and phase fallback.
  left join lateral (
  with form_phase_duration as (
    -- Total dump duration per stand form per phase (single match).
    -- COPR fuel counts are per-match estimates, so we distribute them
    -- across cycles within the same match proportionally by dump duration.
    select
      c.stand_form_id,
      c.phase,
      sum(greatest(coalesce(c.dump_duration, 0.0), 0.0)) as total_duration
    from cycle c
    join stand_form sf2 on sf2.id = c.stand_form_id
    where sf2.deleted_at is null and sf2.id = sf.id
    group by c.stand_form_id, c.phase
  ),
  cycle_estimates as (
    select
      c.stand_form_id,
      c.phase,
      case
        when copr.id is not null and fpd.total_duration > 0 then
          (case c.phase
            when 'auto' then coalesce(copr.auto_fuel_count, 0.0)
            when 'teleop' then coalesce(copr.teleop_fuel_count, 0.0)
            else 0.0
          end)
          / fpd.total_duration
          * greatest(coalesce(c.dump_duration, 0.0), 0.0)
        when copr.id is null and sf3.uses_manual_fuel_estimate = true then
          (case c.bucket
            when 0 then 0.0
            when 1 then 1.0
            when 2 then 2.25
            when 3 then 4.0
            when 4 then 6.0
            when 5 then 8.0
            else 0.0
          end)
          * greatest(coalesce(c.dump_duration, 0.0), 0.0)
        else 0.0
      end as fuel_estimate,
      (
        copr.id is null
        and sf3.uses_manual_fuel_estimate = true
        and c.bucket is not null
      ) as fuel_is_estimated
    from cycle c
    join stand_form sf3 on sf3.id = c.stand_form_id
    join team_match tm on tm.id = sf3.team_match_id
    left join team_event_copr copr on copr.event_id = tm.event_id and copr.team_number = tm.team_number
    left join form_phase_duration fpd on fpd.stand_form_id = c.stand_form_id and fpd.phase = c.phase
    where sf3.deleted_at is null and sf3.id = sf.id
  ),
  cycle_fuel as (
    select
      stand_form_id,
      sum(fuel_estimate) as fuel_active,
      sum(fuel_estimate) filter (where phase = 'auto') as fuel_auto,
      sum(fuel_estimate) filter (where phase = 'teleop') as fuel_teleop,
      bool_or(fuel_is_estimated) as fuel_active_is_estimated,
      bool_or(fuel_is_estimated) filter (where phase = 'auto') as fuel_auto_is_estimated,
      bool_or(fuel_is_estimated) filter (where phase = 'teleop') as fuel_teleop_is_estimated,
      count(*) as cycles_count
    from cycle_estimates
    group by stand_form_id
  )
    select * from cycle_fuel
  ) cf on true
  left join lateral (

    select
      sf2.id as stand_form_id,
      -- Auto climb points from TBA
      (case
        when bd.auto_climb_level is null or bd.auto_climb_level = 0 then 0.0
        when bd.auto_climb_level = 1 then 15.0
        when bd.auto_climb_level = 2 then 20.0
        when bd.auto_climb_level = 3 then 30.0
        else 0.0
      end) as pure_climb_auto,
      -- Endgame climb points from TBA
      (case
        when bd.endgame_climb_level is null or bd.endgame_climb_level = 0 then 0.0
        when bd.endgame_climb_level = 1 then 10.0
        when bd.endgame_climb_level = 2 then 20.0
        when bd.endgame_climb_level = 3 then 30.0
        else 0.0
      end) as pure_climb_teleop,
      -- Combined climb points
      (case
        when bd.auto_climb_level is null or bd.auto_climb_level = 0 then 0.0
        when bd.auto_climb_level = 1 then 15.0
        when bd.auto_climb_level = 2 then 20.0
        when bd.auto_climb_level = 3 then 30.0
        else 0.0
      end)
      +
      (case
        when bd.endgame_climb_level is null or bd.endgame_climb_level = 0 then 0.0
        when bd.endgame_climb_level = 1 then 10.0
        when bd.endgame_climb_level = 2 then 20.0
        when bd.endgame_climb_level = 3 then 30.0
        else 0.0
      end) as pure_climb_total,
      -- Time bonus from latest scout-reported climb attempt
      (case
        when bd.auto_climb_level is null or bd.auto_climb_level = 0 then 0.0
        when bd.auto_climb_level = 1 then 15.0
        when bd.auto_climb_level = 2 then 20.0
        when bd.auto_climb_level = 3 then 30.0
        else 0.0
      end)
      +
      (case
        when bd.endgame_climb_level is null or bd.endgame_climb_level = 0 then 0.0
        when bd.endgame_climb_level = 1 then 10.0
        when bd.endgame_climb_level = 2 then 20.0
        when bd.endgame_climb_level = 3 then 30.0
        else 0.0
      end)
      +
      coalesce(
        (select case
          when cl.climb_duration <= 3.0 then 2.0
          when cl.climb_duration <= 6.0 then 0.0
          else -2.0
         end
         from climb cl where cl.stand_form_id = sf2.id
         order by cl.created_at desc limit 1),
        0.0
      ) as total_climb_pts
    from stand_form sf2
    join team_match tm2 on tm2.id = sf2.team_match_id
    left join tba_match_breakdown bd on bd.team_match_id = tm2.id
    where sf2.deleted_at is null and sf2.id = sf.id

  ) cp on true
  where sf.deleted_at is null
);
--> statement-breakpoint
CREATE OR REPLACE VIEW public.v_team_match_consensus AS (
    select scoped_tm.id as team_match_id,
      consensus.exp_fuel_active, consensus.exp_tower, consensus.clank,
      consensus.pure_climb_total, consensus.pure_climb_auto,
      consensus.pure_climb_teleop, consensus.n_scouts
    from team_match scoped_tm
    cross join lateral (

    select
      l.team_match_id,
      percentile_cont(0.5) within group (order by l.exp_fuel_active)    as exp_fuel_active,
      percentile_cont(0.5) within group (order by l.exp_tower)          as exp_tower,
      percentile_cont(0.5) within group (order by l.clank_match)        as clank,
      percentile_cont(0.5) within group (order by l.pure_climb_total)   as pure_climb_total,
      percentile_cont(0.5) within group (order by l.pure_climb_auto)    as pure_climb_auto,
      percentile_cont(0.5) within group (order by l.pure_climb_teleop)  as pure_climb_teleop,
      count(*)::int as n_scouts
    from v_team_match_scout_latest l
    where l.team_match_id = scoped_tm.id
    group by l.team_match_id

    ) consensus
  );
--> statement-breakpoint
CREATE OR REPLACE VIEW public.v_match_expected_totals AS (
    select
      tm.match_id,

      sum(case when tm.alliance='red'  then coalesce(c.exp_fuel_active, 0.0) else 0.0 end) as exp_red_fuel_active,
      sum(case when tm.alliance='blue' then coalesce(c.exp_fuel_active, 0.0) else 0.0 end) as exp_blue_fuel_active,

      sum(case when tm.alliance='red'  then coalesce(c.exp_tower, 0.0) else 0.0 end) as exp_red_tower,
      sum(case when tm.alliance='blue' then coalesce(c.exp_tower, 0.0) else 0.0 end) as exp_blue_tower,

      sum(case when tm.alliance='red'  then (coalesce(c.exp_fuel_active,0.0)+coalesce(c.exp_tower,0.0)) else 0.0 end) as exp_red_score,
      sum(case when tm.alliance='blue' then (coalesce(c.exp_fuel_active,0.0)+coalesce(c.exp_tower,0.0)) else 0.0 end) as exp_blue_score

    from team_match tm
    left join lateral (
      select * from v_team_match_consensus consensus
      where consensus.team_match_id = tm.id
    ) c on true
    group by tm.match_id
  );
--> statement-breakpoint
CREATE OR REPLACE VIEW public.v_team_rpmagic_match AS (
    with per_team as not materialized (
      select
        tm.match_id,
        tm.team_number,
        tm.alliance,
        coalesce(c.exp_fuel_active, 0.0) as f_k,
        coalesce(c.exp_tower, 0.0)       as t_k
      from team_match tm
      left join lateral (
      select * from v_team_match_consensus consensus
      where consensus.team_match_id = tm.id
    ) c on true
    ),
    calc as (
      select
        p.match_id,
        p.team_number,
        p.alliance,
        case when p.alliance='red' then t.red_f else t.blue_f end as f_with,
        case when p.alliance='red' then t.red_t else t.blue_t end as t_with,
        (case when p.alliance='red' then t.red_f else t.blue_f end) - p.f_k as f_without,
        (case when p.alliance='red' then t.red_t else t.blue_t end) - p.t_k as t_without
      from per_team p
      cross join lateral (
        select
          sum(case when alliance='red' then f_k else 0.0 end) as red_f,
          sum(case when alliance='blue' then f_k else 0.0 end) as blue_f,
          sum(case when alliance='red' then t_k else 0.0 end) as red_t,
          sum(case when alliance='blue' then t_k else 0.0 end) as blue_t
        from per_team peers
        where peers.match_id = p.match_id
      ) t
    ),
    consts as (
      select
        100.0::float as th100,  15.0::float as sf100,
        360.0::float as th360,  30.0::float as sf360,
         50.0::float as thT,     7.0::float as sT
    )
    select
      c.team_number,
      c.match_id,

      (
        (1.0 / (1.0 + exp(-((c.f_with    - k.th100) / k.sf100))))
        -
        (1.0 / (1.0 + exp(-((c.f_without - k.th100) / k.sf100))))
      ) as rpmagic_fuel_100,

      (
        (1.0 / (1.0 + exp(-((c.f_with    - k.th360) / k.sf360))))
        -
        (1.0 / (1.0 + exp(-((c.f_without - k.th360) / k.sf360))))
      ) as rpmagic_fuel_360,

      (
        (1.0 / (1.0 + exp(-((c.t_with    - k.thT) / k.sT))))
        -
        (1.0 / (1.0 + exp(-((c.t_without - k.thT) / k.sT))))
      ) as rpmagic_tower,

      (
        (
          (1.0 / (1.0 + exp(-((c.f_with    - k.th100) / k.sf100))))
          -
          (1.0 / (1.0 + exp(-((c.f_without - k.th100) / k.sf100))))
        )
        +
        (
          (1.0 / (1.0 + exp(-((c.f_with    - k.th360) / k.sf360))))
          -
          (1.0 / (1.0 + exp(-((c.f_without - k.th360) / k.sf360))))
        )
        +
        (
          (1.0 / (1.0 + exp(-((c.t_with    - k.thT) / k.sT))))
          -
          (1.0 / (1.0 + exp(-((c.t_without - k.thT) / k.sT))))
        )
      ) as rpmagic_total
    from calc c
    cross join consts k
  );
--> statement-breakpoint
CREATE OR REPLACE VIEW public.v_team_clank AS (
    select
      tm.team_number,
      avg(coalesce(c.clank, 0.0)) as clank_per_match,
      count(*)::int as matches_count
    from team_match tm
    left join lateral (
      select * from v_team_match_consensus consensus
      where consensus.team_match_id = tm.id
    ) c on true
    group by tm.team_number
  );
