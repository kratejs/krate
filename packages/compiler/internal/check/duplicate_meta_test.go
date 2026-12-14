package check

import "testing"

func TestDuplicateMetaCountsAndFailureThreshold(t *testing.T) {
	const doc = `<html><head><title>Same title</title><meta name="description" content="Same description"></head><body>Page</body></html>`
	const id = "seo/duplicate-meta"
	for _, tc := range []struct {
		name             string
		rules            map[string]Severity
		errors, warnings int
	}{
		{"default", nil, 0, 2},
		{"override", map[string]Severity{id: Error}, 2, 0},
		{"disabled", map[string]Severity{id: Off}, 0, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			findings, err := Run(Config{Active: true, Rules: tc.rules}, []Page{{Route: "/a", HTML: doc}, {Route: "/b", HTML: doc}})
			if err != nil {
				t.Fatal(err)
			}
			var duplicates []Finding
			for _, f := range findings {
				if f.Rule == id {
					duplicates = append(duplicates, f)
				}
			}
			errs, warnings := Counts(duplicates)
			if errs != tc.errors || warnings != tc.warnings || len(duplicates) != errs+warnings || Failing(duplicates, Warning) != (errs+warnings > 0) || Failing(duplicates, Error) != (errs > 0) {
				t.Fatalf("unexpected duplicate severity: %d errors %d warnings for %v", errs, warnings, duplicates)
			}
		})
	}
}
