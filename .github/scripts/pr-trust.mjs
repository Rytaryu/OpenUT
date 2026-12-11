// The documentation App is trusted only for its own repository and paths.
// This module has no API client, token handling, or write operations.
export const DOCS_BOT_ID = 363834118;
export const DOCS_OWNED = /^(README\.md$|docs\/guide\/)/;

const sameRepository = (pr, repo) => typeof repo === 'string'
  && pr?.head?.repo?.full_name === repo && pr?.base?.repo?.full_name === repo;

export const isDocsAppUser = (user) => user?.login === 'openut-docs[bot]'
  && user.type === 'Bot' && user.id === DOCS_BOT_ID;

export function isDocsAppPr(pr, repo) {
  return repo === 'Rytaryu/OpenUT' && sameRepository(pr, repo) && isDocsAppUser(pr?.user);
}

const docsPath = (path) => typeof path === 'string' && DOCS_OWNED.test(path)
  && !path.includes('\\') && !path.includes('\0')
  && path.split('/').every((part) => part !== '' && part !== '.' && part !== '..');

export function isTrustedPr(pr, repo, paths) {
  if (!sameRepository(pr, repo)) return false;
  if (pr?.user?.login === repo.split('/')[0]) return true;
  return isDocsAppPr(pr, repo) && Array.isArray(paths) && paths.length > 0
    && paths.every(docsPath);
}

// GitHub's changed_files count detects a truncated /files listing. Renames
// must include their previous path, which belongs to the same trust boundary.
export function completeFiles(files, pr) {
  return Array.isArray(files)
    && Number.isSafeInteger(pr.changed_files) && pr.changed_files > 0
    && files.length === pr.changed_files
    && files.every((file) => typeof file?.filename === 'string' && file.filename.length > 0
      && (file.previous_filename === undefined || typeof file.previous_filename === 'string')
      && (file.status !== 'renamed' || Boolean(file.previous_filename)))
    && new Set(files.map((file) => file.filename)).size === files.length;
}

/** Both sides of a rename count toward the documentation boundary. */
export const touchedPaths = (files) => files.flatMap((file) => (
  [file.filename, file.previous_filename].filter(Boolean)
));
