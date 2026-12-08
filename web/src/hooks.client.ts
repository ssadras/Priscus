import type { HandleClientError } from '@sveltejs/kit/hooks';

export const handleError: HandleClientError = ({ error }) => ({
  message: error instanceof Error ? error.message : 'Something went wrong',
});
