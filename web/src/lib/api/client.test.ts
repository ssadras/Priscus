import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiError, get, send } from './client';

const fetchMock = vi.fn();
const assign = vi.fn();

function reply(status: number, body?: unknown) {
  fetchMock.mockResolvedValue(
    new Response(body === undefined ? null : JSON.stringify(body), { status }),
  );
}

beforeEach(() => {
  vi.stubGlobal('fetch', fetchMock);
  vi.stubGlobal('location', { pathname: '/hosts/3', search: '?q=a', hash: '', assign });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

describe('api client', () => {
  it('sends the query without empty values', async () => {
    reply(200, []);
    await get('/hosts', { environment: 'cloud', ecosystem: '', drift: undefined });
    expect(fetchMock.mock.calls[0]?.[0]).toBe('/api/v1/hosts?environment=cloud');
  });

  it('maps an error body to ApiError', async () => {
    reply(404, { error: { code: 'not_found', message: 'not found' } });
    const error = await get('/hosts/9').catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(ApiError);
    expect(error).toMatchObject({ status: 404, code: 'not_found', message: 'not found' });
  });

  it('falls back to the status text when the body is not an error object', async () => {
    reply(502);
    await expect(get('/status')).rejects.toMatchObject({ status: 502, code: 'internal' });
  });

  it('redirects to the login page on 401 and keeps the current address', async () => {
    reply(401, { error: { code: 'unauthorized', message: 'login required' } });
    await expect(get('/me')).rejects.toBeInstanceOf(ApiError);
    expect(assign).toHaveBeenCalledWith('/login?next=%2Fhosts%2F3%3Fq%3Da');
  });

  it('does not redirect when the login form itself is refused', async () => {
    vi.stubGlobal('location', { pathname: '/login', search: '', hash: '', assign });
    reply(401, { error: { code: 'unauthorized', message: 'wrong password' } });
    await expect(send('POST', '/auth/login', {})).rejects.toBeInstanceOf(ApiError);
    expect(assign).not.toHaveBeenCalled();
  });

  it('sends mutating requests as JSON', async () => {
    reply(204);
    await send('POST', '/auth/logout');
    const init = fetchMock.mock.calls[0]?.[1] as RequestInit;
    expect(init).toMatchObject({
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: '{}',
    });
  });
});
