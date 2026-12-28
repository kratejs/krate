export default { auth: { providers: [{ id: "custom-idp" }], passkeys: { enabled: true, algorithms: ["ES256"] }, adapter: { dialect: "sqlite" }, twoFactor: { required: true } } };
