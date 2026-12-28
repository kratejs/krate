The icons that the sites built in CI use, as the Iconify API has them, so that
no job depends on that API (`.github/actions/icons`). An icon a test starts to
use is still fetched; the job then names it in a warning. Add it here:

    curl -o .github/icons/<set>/<name>.svg https://api.iconify.design/<set>/<name>.svg

Lucide icons: ISC license, Lucide contributors (lucide.dev/license). Tabler
icons: MIT license, Pawel Kuna (github.com/tabler/tabler-icons).
