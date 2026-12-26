import { Menu } from '../../components/menu';

export default async function App({ children }: any) {
  return <div id="app"><header><Menu /><a id="home" href="/">Home</a></header><main>{children}</main></div>;
}
