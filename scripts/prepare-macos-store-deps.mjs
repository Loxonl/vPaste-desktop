import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

// Patch verified copies only. Cargo path overrides leave the registry and lockfile untouched.
const dir = mkdtempSync(resolve(process.argv[2], "public-api-"));
const cache = join(process.env.CARGO_HOME || join(homedir(), ".cargo"), "registry/cache");
const registries = readdirSync(cache);
const packages = readFileSync("src-tauri/Cargo.lock", "utf8").split("[[package]]");
const paths = ["tao-0.37.1", "wry-0.57.0"].map(crate => {
    const [name, version] = crate.split("-");
    const entry = packages.find(pkg => pkg.includes(`name = "${name}"\nversion = "${version}"`));
    const checksum = entry?.match(/^checksum = "([0-9a-f]{64})"$/m)?.[1];
    if (!checksum) throw new Error(`Review Store patch for ${crate}`);
    let archive;
    for (const registry of registries) {
        const path = join(cache, registry, `${crate}.crate`);
        if (!existsSync(path)) continue;
        const bytes = readFileSync(path);
        if (createHash("sha256").update(bytes).digest("hex") === checksum) {
            archive = bytes;
            break;
        }
    }
    if (!archive) throw new Error(`Missing or invalid locked archive for ${crate}`);
    execFileSync("tar", ["-xzf", "-", "-C", dir], { input: archive });
    return join(dir, crate);
});
execFileSync("patch", ["-p1", "-i", resolve("scripts/mac-app-store-public-api.patch")], { cwd: dir });
const config = join(dir, "config.toml");
writeFileSync(config, `paths = ${JSON.stringify(paths)}\n`);
console.log(config);
