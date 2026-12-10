"use client";

import { cn } from "@/lib/utils";

type Kind = "ctx" | "add" | "del";
interface Line {
  kind: Kind;
  text: string;
  old: number | null;
  new: number | null;
}
interface Hunk {
  header: string;
  lines: Line[];
}

/** Parse a one-file unified diff (`git diff` output) into hunks. */
export function parsePatch(patch: string): Hunk[] {
  const hunks: Hunk[] = [];
  let cur: Hunk | null = null;
  let o = 0;
  let n = 0;
  for (const raw of patch.split("\n")) {
    const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(raw);
    if (m) {
      cur = { header: raw, lines: [] };
      hunks.push(cur);
      o = Number(m[1]);
      n = Number(m[2]);
      continue;
    }
    if (!cur || raw.startsWith("\\")) continue; // file headers, "\ No newline"
    const c = raw[0];
    const text = raw.slice(1);
    if (c === "+") cur.lines.push({ kind: "add", text, old: null, new: n++ });
    else if (c === "-") cur.lines.push({ kind: "del", text, old: o++, new: null });
    else if (c === " " || raw === "") cur.lines.push({ kind: "ctx", text, old: o++, new: n++ });
  }
  // A trailing empty line from the final newline is not context.
  for (const h of hunks) {
    const last = h.lines[h.lines.length - 1];
    if (last && last.kind === "ctx" && last.text === "") h.lines.pop();
  }
  return hunks;
}

const bg: Record<Kind, string> = {
  ctx: "",
  add: "bg-emerald-500/10",
  del: "bg-red-500/10",
};
const sign: Record<Kind, string> = { ctx: " ", add: "+", del: "-" };

function Num({ n }: { n: number | null }) {
  return <td className="w-10 pr-2 text-right align-top text-muted-foreground/70 select-none">{n ?? ""}</td>;
}

function Code({ kind, text }: { kind: Kind; text: string }) {
  return (
    <td className={cn("pr-3 align-top whitespace-pre-wrap break-all", bg[kind])}>
      <span className="select-none text-muted-foreground/70">{sign[kind]}</span>
      {text}
    </td>
  );
}

function Unified({ hunks }: { hunks: Hunk[] }) {
  return (
    <table className="w-full border-collapse font-mono text-xs leading-5">
      <tbody>
        {hunks.map((h, i) => (
          <HunkRows key={i} header={h.header} colSpan={3}>
            {h.lines.map((l, j) => (
              <tr key={j} className={bg[l.kind]}>
                <Num n={l.old} />
                <Num n={l.new} />
                <Code kind={l.kind} text={l.text} />
              </tr>
            ))}
          </HunkRows>
        ))}
      </tbody>
    </table>
  );
}

/** Pair removed and added runs so they sit side by side. */
function rows(lines: Line[]): [Line | null, Line | null][] {
  const out: [Line | null, Line | null][] = [];
  let i = 0;
  while (i < lines.length) {
    if (lines[i].kind === "ctx") {
      out.push([lines[i], lines[i]]);
      i++;
      continue;
    }
    const del: Line[] = [];
    const add: Line[] = [];
    while (i < lines.length && lines[i].kind === "del") del.push(lines[i++]);
    while (i < lines.length && lines[i].kind === "add") add.push(lines[i++]);
    for (let k = 0; k < Math.max(del.length, add.length); k++) out.push([del[k] ?? null, add[k] ?? null]);
  }
  return out;
}

function Split({ hunks }: { hunks: Hunk[] }) {
  return (
    <table className="w-full table-fixed border-collapse font-mono text-xs leading-5">
      <colgroup>
        <col className="w-10" />
        <col />
        <col className="w-10" />
        <col />
      </colgroup>
      <tbody>
        {hunks.map((h, i) => (
          <HunkRows key={i} header={h.header} colSpan={4}>
            {rows(h.lines).map(([l, r], j) => (
              <tr key={j}>
                <Num n={l?.old ?? null} />
                {l ? <Code kind={l.kind === "ctx" ? "ctx" : "del"} text={l.text} /> : <td className="bg-muted/40" />}
                <Num n={r?.new ?? null} />
                {r ? <Code kind={r.kind === "ctx" ? "ctx" : "add"} text={r.text} /> : <td className="bg-muted/40" />}
              </tr>
            ))}
          </HunkRows>
        ))}
      </tbody>
    </table>
  );
}

function HunkRows({ header, colSpan, children }: { header: string; colSpan: number; children: React.ReactNode }) {
  return (
    <>
      <tr>
        <td colSpan={colSpan} className="bg-muted/60 px-2 py-0.5 text-muted-foreground">
          {header}
        </td>
      </tr>
      {children}
    </>
  );
}

export function DiffView({ patch, split }: { patch: string; split: boolean }) {
  const hunks = parsePatch(patch);
  if (hunks.length === 0) return <p className="p-3 text-sm text-muted-foreground">No line changes (mode or rename only).</p>;
  return <div className="overflow-x-auto">{split ? <Split hunks={hunks} /> : <Unified hunks={hunks} />}</div>;
}
