import type { Owner } from './api/types.gen';

export const MIN_PASSWORD_CHARS = 10;

export function passwordProblem(password: string, confirmation: string): string | null {
  if ([...password].length < MIN_PASSWORD_CHARS) {
    return `The password needs at least ${MIN_PASSWORD_CHARS} characters.`;
  }
  return password === confirmation ? null : 'The two passwords differ.';
}

/** Every IANA zone the browser knows, plus UTC and the user's current zone. */
export function timeZones(current: string): string[] {
  const zones = new Set(Intl.supportedValuesOf('timeZone'));
  zones.add('UTC');
  zones.add(current);
  return [...zones].sort();
}

export function withOwner(owners: Owner[], added: Owner): Owner[] {
  return owners.some(({ id }) => id === added.id) ? owners : [...owners, added];
}

/** A host keeps at least one owner, so the last one cannot be removed. */
export function withoutOwner(owners: Owner[], id: number): Owner[] {
  return owners.length <= 1 ? owners : owners.filter((owner) => owner.id !== id);
}

export function describe(caught: unknown): string {
  return caught instanceof Error ? caught.message : 'Something went wrong.';
}
