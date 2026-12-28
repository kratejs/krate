import type { Customer, Plan, Status } from "./customer";

const NAMES = [
  "Alder Labs", "Basalt Studio", "Birchwood Clinic", "Bluefin Logistics", "Bramble Foods", "Canopy Travel",
  "Cedar and Co", "Cobalt Robotics", "Copperline", "Coral Media", "Driftwood Hotels", "Dune Analytics",
  "Elm Street Books", "Ember Energy", "Fernhill School", "Flint Security", "Foxglove Design", "Granite Bikes",
  "Harbor Insurance", "Hazel Kitchens", "Heron Shipping", "Indigo Print", "Ivory Dental", "Juniper Farms",
  "Kestrel Drones", "Lantern Events", "Larkspur Music", "Lichen Outdoor", "Maple Finance", "Marigold Care",
  "Meridian Maps", "Moss Interiors", "Nimbus Weather", "Oakline Legal", "Opal Eyewear", "Orchard Games",
  "Pebble Payments", "Pinecone Toys", "Quarry Tools", "Quill Press", "Ridge Climbing", "Saffron Catering",
  "Slate Architects", "Sorrel Beauty", "Thistle Coffee", "Tidewater Boats", "Willow Pets", "Zephyr Cycles",
];
const PLAN_ORDER: Plan[] = ["team", "starter", "business", "team", "starter"];
const DAY = 24 * 60 * 60 * 1000;

/** Made-up customers who joined over the 14 months before `now`. */
export function sampleCustomers(now: Date): Customer[] {
  return NAMES.map((name, i) => {
    // Spread without a pattern the eye can see, and the same on every run.
    const spread = (i * 29) % NAMES.length;
    const status: Status = spread < 12 && spread % 3 === 1 ? "trial" : i % 11 === 4 ? "canceled" : "active";
    return {
      id: `sample-${i + 1}`,
      name,
      email: `hello@${name.toLowerCase().replace(/[^a-z]+/g, "-")}.example`,
      plan: PLAN_ORDER[(i * 7 + spread) % PLAN_ORDER.length],
      status,
      seats: 3 + ((i * 17) % 38),
      notes: "",
      createdAt: new Date(now.getTime() - Math.round(spread * 8.8 + 1) * DAY).toISOString(),
    };
  });
}
