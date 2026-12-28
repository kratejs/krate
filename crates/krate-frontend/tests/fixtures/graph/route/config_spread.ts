const base = { ssr: true };
export const config = { ...base, "isr": true, ['streaming']: true, revalidate: 1e2, dynamicParams: true };
