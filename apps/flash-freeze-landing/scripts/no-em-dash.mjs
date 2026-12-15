// Fails if any tracked text file contains an em dash (U+2014). The house
// style bans them in code, comments, docs, commit messages, and UI copy.
// Run: pnpm copy-check
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const EM = String.fromCharCode(0x2014);
const files = execFileSync("git", ["ls-files", "-z", "-co", "--exclude-standard", "--", "."], {
  encoding: "utf8",
})
  .split("\0")
  .filter((f) => f && !/\.(png|ico|icns|woff2?|lock)$/.test(f) && !f.endsWith("pnpm-lock.yaml"));
let bad = 0;
for (const f of files) {
  let text;
  try {
    text = readFileSync(f, "utf8");
  } catch {
    continue;
  }
  text.split("\n").forEach((line, i) => {
    if (line.includes(EM)) {
      bad++;
      console.log(`${f}:${i + 1}: ${line.trim().slice(0, 120)}`);
    }
  });
}
if (bad) {
  console.error(
    `\n${bad} line(s) with an em dash. Use a period, comma, colon, or parentheses instead.`
  );
  process.exit(1);
}
console.log(`No em dashes in ${files.length} files.`);
