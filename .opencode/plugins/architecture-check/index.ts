import { execFile } from "node:child_process"
import { existsSync } from "node:fs"
import { dirname, isAbsolute, join, relative, resolve } from "node:path"
import { promisify } from "node:util"
import { Plugin } from "@opencode/plugin"

const exec = promisify(execFile)
const manifest = "ops/architecture-check/Cargo.toml"
const editTools = new Set(["apply_patch", "patch", "edit", "multiedit", "write"])

function checkout(directory: string) {
  for (let path = resolve(directory); ; path = dirname(path)) {
    if (existsSync(join(path, manifest))) return path
    if (dirname(path) === path) return undefined
  }
}

function affectsArchitecture(root: string, directory: string, input: unknown) {
  const object = input && typeof input === "object" ? input as Record<string, unknown> : {}
  const patch = typeof input === "string" ? input : object.patchText ?? object.patch
  const paths = [object.filePath, object.path].filter((value): value is string => typeof value === "string")
  if (typeof patch === "string") {
    for (const match of patch.matchAll(/^\*\*\* (?:Add File|Update File|Delete File|Move to): (.+)\r?$/gm)) {
      paths.push(match[1].trim())
    }
  }
  return paths.length === 0 || paths.some((path) => {
    const file = relative(root, isAbsolute(path) ? path : resolve(directory, path)).replaceAll("\\", "/").toLowerCase()
    return file === "cargo.toml"
      || file === "deny.toml"
      || /^(?:services|runtime|workers|crates)\/.+\.(?:rs|toml)$/.test(file)
      || /^(?:(?:services\/.+\/)?(?:docker-)?compose[^/]*|ops\/deploy\/.+|\.github\/(?:workflows|actions)\/.+)\.ya?ml$/.test(file)
      || /^ops\/deploy\/(?:security|openbao)\//.test(file)
      || file === "ops/openfga/model.fga"
      || file.startsWith("ops/architecture-check/")
  })
}

async function diagnostics(root: string) {
  try {
    await exec("cargo", ["run", "--quiet", "--locked", "--manifest-path", manifest, "--", "."], {
      cwd: root,
      windowsHide: true,
      timeout: 90_000,
      maxBuffer: 128 * 1024,
    })
  } catch (error) {
    const stderr = typeof error === "object" && error !== null && "stderr" in error ? String(error.stderr) : ""
    const findings = stderr.split(/\r?\n/).filter((line) => /: ARCH\d{3}:/.test(line))
    if (findings.length) {
      const sample = findings.slice(0, 12).join("\n")
      const remaining = findings.length > 12 ? `\n${findings.length - 12} more; run the architecture checker for all findings.` : ""
      return `Architecture check:\n${sample}${remaining}`
    }
    const detail = stderr.trim().split(/\r?\n/).find((line) => line.trim())?.slice(0, 300)
    return `Architecture check did not complete${detail ? `: ${detail}` : "."} Run cargo run --locked --manifest-path ${manifest} from the checkout.`
  }
}

export default Plugin.define({
  id: "oodhive.architecture-check",
  async setup(ctx) {
    const root = checkout(ctx.location.directory)
    if (!root) return
    let tail: Promise<unknown> = Promise.resolve()
    await ctx.tool.hook("execute.after", async (event) => {
      if (event.status !== "completed" || !editTools.has(event.tool)) return
      const session = await ctx.session.get({ sessionID: event.sessionID })
      const directory = session.location.directory
      if (checkout(directory) !== root || !affectsArchitecture(root, directory, event.input)) return

      const result = tail.then(() => diagnostics(root))
      tail = result
      const message = await result
      if (!message) return

      const content = event.result.content
      event.result = {
        ...event.result,
        content: typeof content === "string"
          ? `${content}\n\n${message}`
          : [...(content ?? []), { type: "text", text: message }],
      }
    })
  },
})
