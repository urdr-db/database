// The parts of Emmet that Studio uses. Emmet ships its own types, but its
// package.json does not point the bundler resolution at them.
declare module "emmet" {
  export interface ExtractedAbbreviation {
    abbreviation: string;
    location: number;
    start: number;
    end: number;
  }
  export default function expand(abbr: string, config?: { syntax?: string; options?: Record<string, unknown> }): string;
  export function extract(
    line: string,
    pos?: number,
    options?: { type?: "markup" | "stylesheet"; lookAhead?: boolean },
  ): ExtractedAbbreviation | undefined;
}
