import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { packageLicenses } from './package-licenses.mjs';

export { packageLicenses };

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [messages, targetDir, destination] = process.argv.slice(2);
  const count = packageLicenses(readFileSync(messages, 'utf8'), resolve(targetDir), destination);
  console.log(`Collected notices for ${count} crates in the Windows UI probe build`);
}
