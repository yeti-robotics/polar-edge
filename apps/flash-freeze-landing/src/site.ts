// Every outbound link and fact the pages share, in one place.
export const site = {
  name: "Flash Freeze",
  url: "https://flashfreeze.yetirobotics.org",
  email: "yetirobotics@gmail.com",
  team: "YETI Robotics, FRC Team 3506",
  // Releases are published with --latest=false, so link to the filtered list, not /latest.
  downloads: "https://github.com/yeti-robotics/polar-edge/releases?q=flash-freeze-v&expanded=true",
  source: "https://github.com/yeti-robotics/polar-edge/tree/main/apps/flash-freeze",
  policyDate: "December 14, 2026",
} as const;
