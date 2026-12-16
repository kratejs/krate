const tab = 'a';
const tabs = [{ label: 'A' }];
export function View() {
  return <div>{tabs.map((tab) => <span>{tab.label}</span>)}{tab}</div>;
}
