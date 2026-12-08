import { ApiError, get } from '#lib/api/client.ts';
import type { InviteDetails } from '#lib/api/types.gen.ts';

export const load = async ({ params }) => {
  try {
    return { invite: await get<InviteDetails>(`/auth/invite/${params.token}`) };
  } catch (caught) {
    if (caught instanceof ApiError && caught.status === 404) return { invite: null };
    throw caught;
  }
};
