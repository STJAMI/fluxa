/**
 * Renaming template helper matching fluxa-core::post_actions::expand_rename_template.
 * Supported tokens:
 *  {name}     - Original filename without final extension
 *  {ext}      - File extension (without dot)
 *  {date}     - Current date in YYYY-MM-DD local format
 *  {domain}   - Hostname parsed from source URL (e.g. releases.ubuntu.com)
 *  {category} - Category ID or slug
 */

export interface TemplateToken {
  token: string;
  label: string;
  description: string;
}

export const RENAME_TEMPLATE_TOKENS: TemplateToken[] = [
  { token: '{name}', label: 'Name', description: 'Original filename without extension' },
  { token: '{ext}', label: 'Ext', description: 'File extension without leading dot' },
  { token: '{date}', label: 'Date', description: 'Current date in YYYY-MM-DD format' },
  { token: '{domain}', label: 'Domain', description: 'Source website host / domain name' },
  { token: '{category}', label: 'Category', description: 'Assigned category identifier' },
];

export function expandRenameTemplate(
  template: string,
  originalFilename: string,
  sourceUrl: string,
  categoryId: string = 'general',
  fixedDate?: string
): string {
  if (!template.trim()) {
    return originalFilename;
  }

  let stem = originalFilename;
  let ext = '';
  const lastDot = originalFilename.lastIndexOf('.');
  if (lastDot > 0) {
    stem = originalFilename.substring(0, lastDot);
    ext = originalFilename.substring(lastDot + 1);
  } else if (lastDot === 0) {
    stem = originalFilename;
    ext = '';
  }

  let domain = 'unknown';
  try {
    const parsed = new URL(sourceUrl);
    domain = parsed.hostname || 'unknown';
  } catch {
    domain = 'unknown';
  }

  const dateStr =
    fixedDate ||
    (() => {
      const d = new Date();
      const year = d.getFullYear();
      const month = String(d.getMonth() + 1).padStart(2, '0');
      const day = String(d.getDate()).padStart(2, '0');
      return `${year}-${month}-${day}`;
    })();

  let expanded = template
    .replaceAll('{name}', stem)
    .replaceAll('{ext}', ext)
    .replaceAll('{date}', dateStr)
    .replaceAll('{domain}', domain)
    .replaceAll('{category}', categoryId || 'general');

  // Sanitize Windows invalid filename characters: < > : " / \ | ? *
  expanded = expanded.replace(/[<>:"/\\|?*]/g, '_').trim();
  // Remove trailing dots and spaces
  expanded = expanded.replace(/[. ]+$/, '');

  return expanded;
}
