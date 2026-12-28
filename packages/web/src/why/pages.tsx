// A drawing for each kind of site. They stand for the page that was measured;
// they are not pictures of it.
export const PAGES: Record<string, { name: string; host: string; top: string; note: string; title: string; text: string; button: string; more: [string, string]; tints: [string, string] }> = {
  "tailwind-blog": { name: "a blog", host: "journal.example", top: "The journal", note: "Field notes, 6 min read", title: "Out in the mountains", text: "We left before the sun was up, with cold hands and a map nobody trusted. By nine the valley was gone.", button: "Save story", more: ["The ferry at low tide", "Bread for a long walk"], tints: ["#8fb3bd", "#d9a35c"] },
  "learn-dashboard": { name: "a dashboard", host: "board.example", top: "Dashboard", note: "This month", title: "Your overview", text: "Orders are up on last month. Three invoices are still open, and one of them is due on Friday.", button: "View report", more: ["Lake & Sons, due Friday", "Harbour Café, paid"], tints: ["#1948ae", "#7ba4f7"] },
  "saas-starter": { name: "a software site", host: "workspace.example", top: "Workspace", note: "For small teams", title: "Work together", text: "Plans, files and decisions in one place, so nobody has to ask where the latest version is.", button: "Get started", more: ["Plans everyone can see", "Files that stay put"], tints: ["#176456", "#8fd6a8"] },
  "next-starter": { name: "a company site", host: "studio.example", top: "Architecture", note: "Selected work", title: "Our projects", text: "Homes, schools and a library by the harbour. Each one is drawn for the street it stands on.", button: "See work", more: ["A library by the water", "Twelve small homes"], tints: ["#345765", "#e2b85c"] },
  "virtual-event": { name: "a conference site", host: "conf.example", top: "Conference", note: "Two days, online", title: "Meet the speakers", text: "Talks in the morning, workshops after lunch, and a room that stays open until the last question.", button: "Schedule", more: ["Opening talk, 9:00", "Workshop: first build"], tints: ["#d7aaff", "#fcff92"] },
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
