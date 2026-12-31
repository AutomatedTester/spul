/** The GitHub Actions workflow that docs/ci.md gives people to copy, and what
 * its steps say, as far as playing them on one machine takes. */

export interface Step {
  /** `uses`, without its version, or `run`. */
  uses?: string;
  run?: string;
  if?: string;
  /** What is under `with` and `env`, by name. */
  given: Record<string, string>;
}

/** The first workflow in a page or a skill: its first YAML block with jobs,
 * as it reads when it is not indented. */
export function workflow(page: string): string {
  for (const [, indent, block] of page.matchAll(/^( *)```yaml\r?\n([\s\S]*?)^\1```/gm)) {
    if (!/^ *jobs:/m.test(block!)) continue;
    return block!.split(/\r?\n/).map((line) => line.slice(line.startsWith(indent!) ? indent!.length : 0)).join("\n");
  }
  throw new Error("there is no workflow in it");
}

/** The steps of a workflow with one job. It reads the YAML such a workflow is
 * written in, one `name: value` a line or a `|` block, and refuses the rest. */
export function steps(yaml: string): Step[] {
  const [, list] = yaml.split(/^    steps:\n/m);
  if (list === undefined) throw new Error("the workflow has no job with steps");
  return list.split(/^      - /m).slice(1).map((text) => {
    const step: Step = { given: {} };
    const lines = text.trimEnd().split("\n");
    for (let i = 0; i < lines.length; i++) {
      const [, indent, name, value] = /^( *)([\w-]+):(?: (.*?))?(?: #.*)?$/.exec(lines[i]!) ?? [];
      if (name === undefined) throw new Error(`cannot read this line of the workflow: ${lines[i]}`);
      if (value === undefined) {
        if (name !== "with" && name !== "env") throw new Error(`cannot read "${name}" of a step`);
      } else if (value === "|") {
        const block: string[] = [];
        while (lines[i + 1]?.startsWith(`${indent}  `)) block.push(lines[++i]!.trim());
        step.given[name] = block.join("\n");
      } else if (indent!.length > 8) step.given[name] = value;
      else if (name === "uses") step.uses = value.replace(/@v\d+$/, "");
      else if (name === "run" || name === "if") step[name] = value;
      else throw new Error(`a step has "${name}", which nothing here plays`);
    }
    return step;
  });
}
