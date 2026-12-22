import { Where } from "../../components/parts";

export default function ShopLayout({ children }: any) {
  return <section id="shop"><h1>Shop</h1><Where.Provider value="in the shop">{children}</Where.Provider><p id="after">below</p></section>;
}
