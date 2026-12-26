import { headers } from '@krate/runtime/server';
import { Providers } from '../components/providers';

export default async function Root({ children }: any) {
  await headers();
  return <Providers>{children}</Providers>;
}
