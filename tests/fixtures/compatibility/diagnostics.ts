export interface Probe {
  name: string;
  timeoutMs?: number;
  run(signal: AbortSignal): unknown;
}

export interface ProbeResult {
  name: string;
  status: "passed" | "missing" | "failed" | "timeout";
  ms: number;
  detail?: string;
  stack?: string;
}

export interface Report {
  viewport: { width: number; height: number };
  results: ProbeResult[];
  errors: string[];
}

export const reportPrefix = "[gpuijs compatibility] ";
export const progressPrefix = "[gpuijs compatibility probe] ";

class MissingAPI extends Error {}

export function requireMethod<T extends object, K extends keyof T>(target: T, key: K, name: string): void {
  if (typeof target[key] !== "function") throw new MissingAPI(name + " is unavailable");
}

export function equal(actual: unknown, expected: unknown): void {
  if (Bun.deepEquals(actual, expected, true)) return;
  const describe = (value: unknown) => Bun.inspect(value, { depth: 2, colors: false }).slice(0, 500);
  throw new Error(`Expected ${describe(expected)}, received ${describe(actual)}`);
}

export function untilFrame(signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    signal.throwIfAborted();
    const id = requestAnimationFrame(() => {
      signal.removeEventListener("abort", cancel);
      resolve();
    });
    const cancel = () => {
      cancelAnimationFrame(id);
      reject(signal.reason);
    };
    signal.addEventListener("abort", cancel, { once: true });
  });
}

export async function runProbes(probes: Probe[], onResult: (result: ProbeResult) => void, onStart?: (name: string) => void): Promise<ProbeResult[]> {
  const results: ProbeResult[] = [];
  for (const probe of probes) {
    onStart?.(probe.name);
    const start = performance.now();
    const lifetime = new AbortController();
    // Software-rendered VMs need the same probes with looser deadlines: scale every probe
    // timeout with GPUIJS_COMPAT_TIME_SCALE (default 1) instead of editing each case.
    const scale = Number(process.env.GPUIJS_COMPAT_TIME_SCALE ?? 1) || 1;
    const timeoutMs = (probe.timeoutMs ?? 1500) * scale;
    const deadline = new Error(`No result within ${timeoutMs} ms`);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const result: ProbeResult = { name: probe.name, status: "passed", ms: 0 };
    try {
      const timeout = new Promise<never>((_, reject) => {
        timer = setTimeout(() => {
          reject(deadline);
          lifetime.abort(deadline);
        }, timeoutMs);
      });
      await Promise.race([Promise.resolve().then(() => probe.run(lifetime.signal)), timeout]);
    } catch (error) {
      result.status = error instanceof MissingAPI ? "missing" : error === deadline ? "timeout" : "failed";
      result.detail = error instanceof Error ? error.message : String(error);
      if (error instanceof Error) result.stack = error.stack;
    } finally {
      clearTimeout(timer);
      lifetime.abort();
    }
    result.ms = Math.round(performance.now() - start);
    results.push(result);
    onResult(result);
  }
  return results;
}
