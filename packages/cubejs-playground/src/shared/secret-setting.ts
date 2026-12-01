// Whether a connection setting holds a secret, so its field is masked:
// the same words the server's `is_secret` (cubeserver handlers/data_sources.rs)
// keeps out of the edit form — a password, secret, token, credentials
// (a service account's JSON key), a private key, or any `*_KEY`.
export function isSecretSetting(env: string): boolean {
  const name = env.toUpperCase();
  return /PASS|PWD|SECRET|TOKEN|CREDENTIAL|PRIVATE_KEY/.test(name) || name.endsWith('KEY');
}
