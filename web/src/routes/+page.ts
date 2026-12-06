// Open the default chat when the user visits the root URL.
import { redirect } from '@sveltejs/kit';

export function load() {
  redirect(307, '/chat');
}
