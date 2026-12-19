export interface MergeCoverageOptions {
  webRoot?: string;
  reportsDir?: string;
  unitJsonPath?: string;
  v8Dir?: string;
  projectRoot?: string;
}

export interface CoverageTotalsSummary {
  total: number;
  covered: number;
  skipped: number;
  pct: number | "Unknown";
}

export interface MergeCoverageResult {
  unitFiles: number;
  e2eFiles: number;
  mergedFiles: number;
  summary: {
    lines: CoverageTotalsSummary;
    statements: CoverageTotalsSummary;
    functions: CoverageTotalsSummary;
    branches: CoverageTotalsSummary;
  };
}

export function mergeUnitAndPlaywrightCoverage(
  options?: MergeCoverageOptions,
): Promise<MergeCoverageResult>;
