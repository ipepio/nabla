// Only finite observations count toward coverage. Negative deltas are allowed,
// but counters taken from the transcript must be non-negative.
export type Status = "measured" | "estimated" | "unavailable";
export interface Metric {
  status: Status;
  value: number | null;
  unit: string;
  provenance: string;
  observed?: number;
  total?: number;
}

export function count(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

export function metric(value: number | null, unit: string, provenance: string, estimated = false): Metric {
  return Number.isFinite(value)
    ? { value, unit, provenance, status: estimated ? "estimated" : "measured" }
    : { value: null, unit, provenance, status: "unavailable" };
}

export function ratio(n: number | null, d: number | null): number | null {
  return n === null || d === null || d <= 0 ? null : 100 * n / d;
}

export function samples(values: (number | null)[], unit: string, source: string,
                        method: "sum" | "median" | "p95" | "max" = "sum", estimated = false): Metric {
  const valid = values.filter((x): x is number => x !== null && Number.isFinite(x));
  const n = valid.length;
  let value: number | null = null;
  if (n) {
    if (method === "sum") value = valid.reduce((a, b) => a + b, 0);
    else {
      valid.sort((a, b) => a - b);
      if (method === "median") value = (valid[Math.floor((n - 1) / 2)] + valid[Math.floor(n / 2)]) / 2;
      if (method === "p95" && n >= 20) value = valid[Math.ceil(n * 0.95) - 1];
      if (method === "max") value = valid[n - 1];
    }
  }
  return { ...metric(value, unit, `${method}: ${source}`, estimated), observed: n, total: values.length };
}
