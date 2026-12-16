// Offline only. stdout is a report; errors must never expose local paths or input.
import { readFile } from "node:fs/promises";
import { analyzeEntries, type Session } from "./context-baseline/analyze.ts";
import { inputFiles, loadJsonlFile } from "./context-baseline/parse.ts";
import { buildReport, compare, type Report } from "./context-baseline/report.ts";

const help = `Usage: node scripts/context-baseline.ts <file.jsonl|directory> [--json]
       node scripts/context-baseline.ts compare <before.json> <after.json> [--json]`;

function display(n: number | null) {
  if (n === null) return "n/a";
  return Number.isInteger(n) ? String(n) : String(Number(n.toPrecision(7)));
}

function human(report: Report) {
  const lines = [report.version, `Coverage: ${JSON.stringify(report.coverage)}`];
  for (const [name, m] of Object.entries(report.metrics)) {
    const coverage = m.total === undefined ? "" : ` (${m.observed}/${m.total})`;
    lines.push(`${name}: ${display(m.value)} ${m.unit} [${m.status}]${coverage}`);
  }
  lines.push("\nTools by stored text bytes: calls / results / bytes / recorded work ms");
  const sorted = [...report.tools.tools].sort((a, b) => (b.bytes.value ?? -1) - (a.bytes.value ?? -1));
  for (const t of sorted) {
    lines.push(`${t.name}: ${t.calls} / ${t.results} / ${display(t.bytes.value)} / ${display(t.measuredDurationMs.value)}`);
  }
  lines.push("\nSession: estimated elapsed ms / compaction % / summary characters in append order");
  for (const s of report.sessions) {
    const sizes = s.compactions.items.map(c => display(c.summaryChars.value));
    const { elapsedMs, compactionPct } = s.timing;
    lines.push(`${s.source}: ${display(elapsedMs.value)} / ${display(compactionPct.value)} / ${sizes.join(" → ") || "none"}`);
  }
  lines.push("Times are segment estimates. Delegation is part of tool time. See --json for individual samples and coverage.");
  return lines.join("\n");
}

async function main(args: string[]) {
  const json = args.includes("--json");
  const paths = args.filter(arg => arg !== "--json");
  if (paths[0] === "--help") return help;
  if (paths[0] === "compare" && paths.length === 3) {
    const read = async (path: string): Promise<unknown> => JSON.parse(await readFile(path, "utf8"));
    const result = compare(await read(paths[1]), await read(paths[2]));
    if (json) return JSON.stringify(result);
    const rows = result.changes.map(c => {
      const coverage = (r: typeof c.before) => r.total === null ? "" : ` (${r.observed}/${r.total})`;
      return `${c.name} [${c.unit}]: ${display(c.before.value)}${coverage(c.before)} → ${display(c.after.value)}${coverage(c.after)}; Δ ${display(c.delta)} (${display(c.percent)}%)`;
    });
    return ["Compare matching workloads only. Parentheses show sample coverage.", ...rows].join("\n");
  }
  if (paths.length !== 1 || paths[0] === "compare") throw new Error("Invalid arguments");
  const files: Session[] = [];
  for await (const source of inputFiles(paths[0])) {
    const { entries } = await loadJsonlFile(source);
    files.push(analyzeEntries(entries, { source }));
  }
  if (!files.length) throw new Error("No files");
  const report = buildReport(files);
  return json ? JSON.stringify(report) : human(report);
}

main(process.argv.slice(2)).then(console.log).catch(() => {
  console.error(`Cannot analyze input. Check arguments, readable JSONL files or report versions.\n${help}`);
  process.exitCode = 1;
});
