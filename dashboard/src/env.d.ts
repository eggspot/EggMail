declare module '*.css';
declare module '*.svg' {
  const address: string;
  export default address;
}

interface ImportMeta {
  readonly env: { readonly BASE_URL: string };
}
