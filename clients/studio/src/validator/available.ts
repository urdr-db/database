// Whether this build of Studio carries its schema validator: a build
// without `npm run validator` (a quick development server) does not.
export const VALIDATOR_BUILT = Object.keys(import.meta.glob("./pkg/urdr_validate_wasm.js")).length > 0;
