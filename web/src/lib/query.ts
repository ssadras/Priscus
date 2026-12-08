export function withParam(search: string, key: string, value: string): string {
  const query = new URLSearchParams(search);
  if (value) query.set(key, value);
  else query.delete(key);
  return `?${query}`;
}
