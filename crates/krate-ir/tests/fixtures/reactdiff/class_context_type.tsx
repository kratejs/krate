import { Component, createContext } from "react";

const Locale = createContext("en");

class Greeting extends Component<{ name: string }> {
  static contextType = Locale;
  declare context: string;

  render() {
    const hello = this.context === "fr" ? "Bonjour" : this.context === "de" ? "Hallo" : "Hello";
    return (
      <p className="greeting">
        {hello}, {this.props.name}
      </p>
    );
  }
}

class NoContext extends Component {
  render() {
    return <p>keys {Object.keys(this.context).length}</p>;
  }
}

export default function Fixture() {
  return (
    <div>
      <Greeting name="outside" />
      <Locale.Provider value="fr">
        <Greeting name="inside" />
        <Locale.Provider value="de">
          <Greeting name="nested" />
        </Locale.Provider>
      </Locale.Provider>
      <NoContext />
    </div>
  );
}
