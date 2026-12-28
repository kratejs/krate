export default {
  site: { name: process.env.KRATE_FIXTURE_SITE, url: process.env.KRATE_FIXTURE_URL },
  cache: { adapter: "redis", url: process.env.KRATE_FIXTURE_REDIS },
};
