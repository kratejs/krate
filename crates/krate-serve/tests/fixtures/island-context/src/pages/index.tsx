import { PreactTip } from '../components/PreactTip';
import { RealTip } from '../components/RealTip';
async function Section({ children }: { children: any }) {
  await Promise.resolve();
  return <section>{children}</section>;
}
export default async function Page() {
  await Promise.resolve();
  return <main><Section><PreactTip /></Section><RealTip /></main>;
}
