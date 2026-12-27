// A drawing for each kind of site. They stand for the page that was measured;
// they are not pictures of it.
export const PAGES: Record<string, { name: string; top: string; title: string; button: string }> = {
  "tailwind-blog": { name: "a blog", top: "The journal", title: "Out in the mountains", button: "Save story" },
  "learn-dashboard": { name: "a dashboard", top: "Dashboard", title: "Your overview", button: "View report" },
  "saas-starter": { name: "a software site", top: "Workspace", title: "Work together", button: "Get started" },
  "next-starter": { name: "a company site", top: "Architecture", title: "Our projects", button: "See work" },
  "virtual-event": { name: "a conference site", top: "Conference", title: "Meet the speakers", button: "Schedule" },
};

const PETALS = [0, 45, 90, 135, 180, 225, 270, 315];
const ORBITS = [0, 18, 36, 54, 72, 90, 108, 126, 144, 162];

export function Drawing(props: { id: string }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 180 134">
      <g showIf={props.id === "tailwind-blog"}>
        <path d="M0 0H180V134H0z" fill="#ffdbad" />
        <circle cx="117" cy="50" r="32" fill="#ff7819" />
        <path fill="#c86535" d="M0 94L57 31 130 106 180 63V134H0" />
        <path fill="#743e30" d="M0 68L75 110 133 74 180 94V134H0" />
        <path fill="#262123" d="M0 114Q60 123 180 92V134H0" />
      </g>
      <g showIf={props.id === "learn-dashboard"}>
        <path d="M0 0H180V134H0z" fill="#d9e7ff" />
        <path d="M12 116H167M12 84H167M12 52H167M12 20H167" stroke="white" stroke-width="2" />
        <path d="M15 99L48 56 77 70 106 40 127 51 164 21V116H15" fill="#a8c7fe" />
        <path d="M15 99L48 56 77 70 106 40 127 51 164 21" fill="none" stroke="#1948ae" stroke-width="5" />
      </g>
      <g showIf={props.id === "saas-starter"}>
        <path d="M0 0H180V134H0z" fill="#d8eeda" />
        <g transform="translate(90 70)" fill="#176456">
          {PETALS.map((a) => <ellipse rx="15" ry="33" cy="-24" transform={"rotate(" + a + ")"} />)}
          <circle r="19" fill="#bcf8cf" />
        </g>
      </g>
      <g showIf={props.id === "next-starter"}>
        <path d="M0 0H180V134H0z" fill="#ffedbd" />
        <path d="M0 134V71L59 45V134M62 134V31L131 0V134M134 134V69L180 49V134" fill="#345765" />
        <path d="M12 75V134M30 68V134M46 60V134M78 35V134M96 27V134M115 19V134M147 73V134M164 66V134" stroke="#95c7c1" stroke-width="7" />
      </g>
      <g showIf={props.id === "virtual-event"}>
        <path d="M0 0H180V134H0z" fill="#291a57" />
        {ORBITS.map((a) => <ellipse cx="90" cy="67" rx="70" ry="25" transform={"rotate(" + a + " 90 67)"} fill="none" stroke="#d7aaff" stroke-width="3" />)}
        <circle cx="90" cy="67" r="13" fill="#fcff92" />
      </g>
    </svg>
  );
}
