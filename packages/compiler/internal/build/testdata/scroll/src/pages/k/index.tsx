import Status from '../../components/status';
import Sections from '../../components/sections';

export default function Home() {
  return (
    <main>
      <h1 id="title">home</h1>
      <Status />
      <div id="inner" data-lenis-prevent style="height: 200px; overflow: auto; border: 1px solid">
        <div style="height: 2000px">inner scroller</div>
      </div>
      <Sections prefix="home" />
    </main>
  );
}
