// The daemon speaks JSON with base64url where the browser wants bytes. The browsers' own converters
// (parseCreationOptionsFromJSON and friends) are too new to rely on.

export function toBytes(text: string): Uint8Array<ArrayBuffer> {
  return Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
}
export function toText(data: ArrayBuffer): string {
  return btoa(String.fromCharCode(...new Uint8Array(data))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

const withIds = (list: { id: string }[] | undefined) => list?.map((c) => ({ ...c, id: toBytes(c.id) })) as PublicKeyCredentialDescriptor[] | undefined;

/** Why this page cannot use passkeys, or null. */
export function passkeyProblem(): string | null {
  if (!isSecureContext) return "Passkeys need https, or localhost.";
  if (!("PublicKeyCredential" in window)) return "This browser does not support passkeys.";
  if (/^[\d.]+$|^\[/.test(location.hostname)) return "Passkeys need a name in the address bar, not a number. Use localhost or your domain.";
  return null;
}

function explain(error: unknown): Error {
  const name = error instanceof DOMException ? error.name : "";
  if (name === "NotAllowedError" || name === "AbortError") return new Error("The passkey was cancelled or took too long. Try again.");
  if (name === "InvalidStateError") return new Error("This device already has a passkey here.");
  if (name === "SecurityError") return new Error("Passkeys do not work at this address. Use the address where you added them.");
  return error instanceof Error ? error : new Error(String(error));
}

export async function createPasskey(options: any): Promise<unknown> {
  const o = options.publicKey ?? options;
  let credential: PublicKeyCredential;
  try {
    credential = (await navigator.credentials.create({
      publicKey: { ...o, challenge: toBytes(o.challenge), user: { ...o.user, id: toBytes(o.user.id) }, excludeCredentials: withIds(o.excludeCredentials) },
    })) as PublicKeyCredential;
  } catch (error) {
    throw explain(error);
  }
  const response = credential.response as AuthenticatorAttestationResponse;
  return {
    ...common(credential),
    response: {
      clientDataJSON: toText(response.clientDataJSON),
      attestationObject: toText(response.attestationObject),
      transports: response.getTransports?.() ?? [],
    },
  };
}

export async function usePasskey(options: any): Promise<unknown> {
  const o = options.publicKey ?? options;
  let credential: PublicKeyCredential;
  try {
    credential = (await navigator.credentials.get({
      publicKey: { ...o, challenge: toBytes(o.challenge), allowCredentials: withIds(o.allowCredentials) },
    })) as PublicKeyCredential;
  } catch (error) {
    throw explain(error);
  }
  const response = credential.response as AuthenticatorAssertionResponse;
  return {
    ...common(credential),
    response: {
      clientDataJSON: toText(response.clientDataJSON),
      authenticatorData: toText(response.authenticatorData),
      signature: toText(response.signature),
      userHandle: response.userHandle ? toText(response.userHandle) : null,
    },
  };
}

const common = (c: PublicKeyCredential) => ({
  id: c.id,
  rawId: toText(c.rawId),
  type: c.type,
  authenticatorAttachment: c.authenticatorAttachment,
  clientExtensionResults: c.getClientExtensionResults(),
});
