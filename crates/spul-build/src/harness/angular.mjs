// Builds a component's harness page with the project's own Angular build, run
// in its workspace. The build is the one `ng build` runs, with the project's
// options in angular.json: only what makes the page its entry is changed, and
// what it makes besides the page's own files is left out.
//
// Exits with 2 for the project's own failure, in words, and with 1 for
// Spul's.
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const { root, out, page, assets, entry, modules, sources, css, workspace: file, project } = JSON.parse(
  readFileSync(0, "utf8"),
);
const end = (code, why) => {
  process.stderr.write(why);
  process.exit(code);
};
const posix = (path) => path.split(sep).join("/");

// Everything is taken from where the project has it, through the package that
// depends on it, so the versions are the ones `ng build` uses.
const own = realpathSync(process.cwd());
const from = (base, ...names) => names.reduce((at, name) => createRequire(at).resolve(name), base);
const start = join(own, "package.json");
let angular;
let build;
let ts;
try {
  try {
    build = from(start, "@angular/build/package.json");
  } catch {
    build = from(start, "@angular-devkit/build-angular/package.json", "@angular/build/package.json");
  }
  const load = async (...names) => {
    const loaded = await import(pathToFileURL(from(build, ...names)).href);
    return { ...loaded.default, ...loaded };
  };
  const architect = "@angular-devkit/architect";
  angular = {
    ...(await load("@angular/build")),
    ...(await load(architect)),
    ...(await load(architect + "/node")),
    ...(await load(architect, "@angular-devkit/core")),
    ...(await load(architect, "@angular-devkit/core/node")),
  };
  ts = await load("typescript");
} catch (e) {
  end(1, `the project's Angular build does not load; are its packages installed? ${e.message}`);
}
const { Architect, WorkspaceNodeModulesArchitectHost, buildApplication, createBuilder, logging, schema, workspaces } =
  angular;

const read = (path) => JSON.parse(readFileSync(path, "utf8"));
const [major, minor] = read(build).version.split(".").map(Number);

let workspace;
try {
  const host = workspaces.createWorkspaceHost(new angular.NodeJsSyncHost());
  ({ workspace } = await workspaces.readWorkspace(resolve(file), host, workspaces.WorkspaceFormat.JSON));
} catch (e) {
  end(1, `${file} does not load: ${e.message}`);
}
const target = workspace.projects.get(project)?.targets.get("build");
if (!target) end(1, `the project ${project} in ${file} has no build target`);
const APPLICATIONS = ["@angular/build:application", "@angular-devkit/build-angular:application"];
const LIBRARIES = ["@angular/build:ng-packagr", "@angular-devkit/build-angular:ng-packagr"];
const library = LIBRARIES.includes(target.builder);
if (!library && !APPLICATIONS.includes(target.builder)) {
  end(1, `${project} is built by ${target.builder}; Spul builds harness pages with ${APPLICATIONS[0]}`);
}

let failed = [];
// Puts the page's own module in place of the app's main.ts.
const entries = {
  name: "spul:harness-page",
  setup(build) {
    build.onResolve({ filter: /./ }, ({ kind, path }) => {
      if (kind === "entry-point" && build.initialOptions.entryPoints?.main === path) {
        return { path: "the page", namespace: "spul", pluginData: entry };
      }
    });
    build.onResolve({ filter: /^spul:/ }, ({ path }) =>
      path in modules
        ? { path: realpathSync(modules[path]) }
        : // Angular's own plugin takes any path that ends as a script's does for a file.
          { path: `${path} of Spul`, namespace: "spul", pluginData: sources[path] },
    );
    // Beside the project's own files, so that its packages are what they are
    // for the component.
    build.onLoad({ filter: /./, namespace: "spul" }, ({ pluginData }) => ({
      contents: pluginData,
      loader: "js",
      resolveDir: own,
    }));
    build.onEnd((result) => {
      failed = result.errors;
    });
  },
};

const installed = (name) => {
  try {
    return Boolean(from(start, name));
  } catch {
    return false;
  }
};

// What a library has of an application's options. An app gives its components
// the rest.
const ofLibrary = (options) => {
  const settings = join(own, options.project ?? join(workspace.projects.get(project).root, "ng-package.json"));
  const { inlineStyleLanguage, styleIncludePaths } = existsSync(settings)
    ? ts.parseConfigFileTextToJson(settings, readFileSync(settings, "utf8")).config
    : {};
  return {
    tsConfig: options.tsConfig ?? "tsconfig.json",
    inlineStyleLanguage,
    stylePreprocessorOptions: styleIncludePaths && {
      includePaths: styleIncludePaths.map((path) => relative(own, resolve(dirname(settings), path))),
    },
    polyfills: [...(major < 21 ? ["zone.js"] : []), "@angular/localize/init"].filter(installed),
  };
};

const base = (options) => {
  const index = typeof options.index === "object" ? options.index.input : options.index;
  const html = join(own, index || join(workspace.projects.get(project).sourceRoot ?? "src", "index.html"));
  const tag = existsSync(html) && /<base\s[^>]*href\s*=\s*["']?([^"'\s>]*)/i.exec(readFileSync(html, "utf8"));
  const href = options.baseHref ?? (tag ? tag[1] : "/");
  // Relative to the app's own page, which is not where this one is.
  return /^([a-z][a-z\d+.-]*:|\/\/)/i.test(href) ? href : new URL(href, "http://app/").pathname;
};

// The project's tsconfig, with the page's modules, which it may leave out, as
// it does tests. It is where the project's packages are found from.
const temporary = join(own, "node_modules", ".spul", `tsconfig.${basename(assets)}.${process.pid}.json`);
const tsconfig = (path, files) => {
  const named = join(own, path);
  const { config, error } = ts.readConfigFile(named, ts.sys.readFile);
  // Angular says what is wrong with it.
  if (error) return path;
  const { fileNames } = ts.parseJsonConfigFileContent(config, ts.sys, dirname(named), undefined, named);
  mkdirSync(dirname(temporary), { recursive: true });
  writeFileSync(temporary, JSON.stringify({ extends: named, files: [...new Set([...files, ...fileNames])], include: [] }));
  return relative(own, temporary);
};

let href = "/";
// The files an app loads for itself while it runs, by the names it knows.
let later = [];
const lazy = (entries, extension) =>
  (entries ?? [])
    .filter((entry) => entry.inject === false)
    .map(({ input, bundleName }) => (bundleName ?? basename(input).replace(/\.[^.]*$/, "")) + extension);

const asPage = (given) => {
  const options = library ? ofLibrary(given) : given;
  if (!library) href = base(options);
  later = [...lazy(options.styles, ".css"), ...lazy(options.scripts, ".js")];
  const { optimization = true } = options;
  const chosen = typeof optimization === "object" ? optimization : { scripts: optimization, styles: optimization };
  const styles = typeof chosen.styles === "object" ? chosen.styles : { minify: chosen.styles ?? true };
  const code = Object.values(modules)
    .filter((f) => /\.[cm]?tsx?$/.test(f))
    .map((f) => realpathSync(f));
  return {
    ...options,
    browser: "src/main.ts",
    tsConfig: tsconfig(options.tsConfig, code),
    // From 22.3 only what the page reaches has to compile. Before, all that
    // the tsconfig names does, as it has to for the app.
    ...((major > 22 || (major === 22 && minor >= 3)) && { rootFiles: code }),
    index: { input: relative(own, realpathSync(page)), output: "index.html" },
    baseHref: href,
    // Where the page finds its code and what its stylesheets name.
    deployUrl: `${assets}/`,
    styles: [...(options.styles ?? []), ...css.map((f) => relative(own, realpathSync(f)))],
    outputPath: { base: realpathSync(out), browser: "site", media: "media" },
    outputHashing: "all",
    // The page has no part of its stylesheets, or of another host's, in it.
    optimization: {
      scripts: chosen.scripts ?? true,
      styles: { ...styles, inlineCritical: false },
      fonts: false,
    },
    statsJson: true,
    deleteOutputPath: false,
    extractLicenses: false,
    progress: false,
    watch: false,
    localize: false,
    budgets: undefined,
    // Nothing else gives the page the packages an app leaves out.
    externalDependencies: undefined,
    serviceWorker: false,
    subresourceIntegrity: false,
    security: undefined,
    server: undefined,
    ssr: undefined,
    prerender: undefined,
    appShell: undefined,
    outputMode: undefined,
  };
};

class Host extends WorkspaceNodeModulesArchitectHost {
  async loadBuilder() {
    return createBuilder((options, context) => buildApplication(asPage(options), context, { codePlugins: [entries] }));
  }
}

const said = [];
const logger = new logging.Logger("spul");
logger.subscribe(({ level, message }) => {
  if (level === "error" || level === "fatal") said.push(message);
});
const registry = new schema.CoreSchemaRegistry();
registry.addPostTransform(schema.transforms.addUndefinedDefaults);
const architect = new Architect(new Host(workspace, own), registry);

const plain = (text) => String(text).replace(/\x1b\[[0-9;]*m/g, "").trim();
const real = realpathSync(root);
let built;
try {
  const run = await architect.scheduleTarget({ project, target: "build" }, {}, { logger });
  built = await run.result;
  await run.stop();
} catch (e) {
  built = { success: false, error: e.message };
} finally {
  rmSync(temporary, { force: true });
}
if (!built.success) {
  const [first] = failed;
  if (!first) end(2, plain(said.join("\n") || built.error || "the Angular build failed and did not say why"));
  const { location } = first;
  const at = location && resolve(own, location.file);
  const where = at && existsSync(at) ? `${posix(relative(real, realpathSync(at)))}:${location.line}: ` : "";
  end(2, plain(where + first.text));
}

// What the build made from code is under the page's own path, where the code
// looks for it. The rest are the project's assets, at the base of its app.
const stats = readdirSync(out).filter((name) => /^(browser-)?stats\.json$/.test(name));
const code = stats.flatMap((name) => Object.keys(read(join(out, name)).outputs));
stats.forEach((name) => rmSync(join(out, name)));
writeFileSync(join(out, "built.json"), JSON.stringify({ base: href, code, later }));
process.exit(0);
