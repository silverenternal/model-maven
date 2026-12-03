import { readFile, readdir, writeFile } from "node:fs/promises";

const root = new URL("./", import.meta.url);
const lock = JSON.parse(await readFile(new URL("package-lock.json", root), "utf8"));
const sections = [];
for (const [directory, item] of Object.entries(lock.packages)) {
  if (!directory || item.dev) continue;
  const source = new URL(directory + "/", root);
  const files = (await readdir(source)).filter(name => /^(license|copying|notice)/i.test(name)).sort();
  if (!files.length) throw new Error("Missing license for " + directory);
  const title = directory.split("node_modules/").at(-1) + " " + item.version;
  const contents = await Promise.all(files.map(name => readFile(new URL(name, source), "utf8")));
  sections.push(title + "\n" + "-".repeat(title.length) + "\n" + contents.map(text => text.trimEnd()).join("\n\n"));
}
await writeFile(new URL("embedded/LICENSES.txt", root), sections.join("\n\n") + "\n");
