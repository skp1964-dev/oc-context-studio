// @ts-check
// OC Context Studio — typed RPC contract shared by the server part, the
// Desktop GUI part and other clients. Every method returns plain text from
// `ocstudio-cli`; failures use the declared `failed` error.

import { Rpc } from "@opencode/plugin/rpc";

/** @type {any} */
const EMPTY = { type: "object", additionalProperties: false };

/** @type {any} */
const NAME = {
  type: "object",
  properties: { name: { type: "string" } },
  required: ["name"],
  additionalProperties: false,
};

/** @type {any} */
const SESSION_AGENT = {
  type: "object",
  properties: {
    sessionID: { type: "string" },
    agent: { type: "string" },
  },
  required: ["sessionID", "agent"],
  additionalProperties: false,
};

/** @type {any} */
const TEXT = {
  type: "object",
  properties: { text: { type: "string" } },
  required: ["text"],
  additionalProperties: false,
};

/** @type {any} */
const FAILED = {
  type: "object",
  properties: { message: { type: "string" } },
  required: ["message"],
  additionalProperties: false,
};

/** @param {any} input */
const read = (input) => ({ input, output: TEXT, errors: { failed: FAILED } });

export const Ocstudio = Rpc.define({
  id: "ocstudio",
  methods: {
    listProfiles: read(EMPTY),
    showProfile: read(NAME),
    budget: read(NAME),
    doctor: read(EMPTY),
    applyProfile: read(NAME),
    revertProfile: read(NAME),
    registerProfileAgent: read(NAME),
    switchSessionAgent: read(SESSION_AGENT),
    status: read(EMPTY),
    tools: read(EMPTY),
    skills: read(EMPTY),
    snapshot: read(EMPTY),
  },
  events: {},
});
