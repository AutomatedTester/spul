import { Router } from "express";
import type { Carrier } from "../carrier.ts";
import { HttpError } from "../errors.ts";
import type { Returns } from "./repository.ts";
import { NewReturn, ReturnId, ReturnQuery, type Return } from "./schema.ts";

export function returnsRouter(returns: Returns, carrier: Carrier): Router {
  const router = Router();

  async function existing(given: unknown): Promise<Return> {
    const id = ReturnId.parse(given);
    const found = await returns.find(id);
    if (!found) throw new HttpError(404, "unknown_return", `There is no return ${id}.`);
    return found;
  }

  /** Has the carrier book a label, and gives the return with it. */
  async function label(booked: Return): Promise<Return> {
    await returns.labelled(booked.id, await carrier.bookLabel(booked));
    return existing(booked.id);
  }

  router.post("/", async (req, res) => {
    const created = await returns.create(NewReturn.parse(req.body));
    res.location(`/returns/${created.id}`).status(201);
    try {
      res.json(await label(created));
    } catch (error) {
      // The customer's return stands: a label can be asked for later.
      req.log.warn(error, "no label for return %d", created.id);
      res.json(created);
    }
  });

  router.get("/", async (req, res) => {
    const { order } = ReturnQuery.parse(req.query);
    res.json({ returns: await returns.list(order) });
  });

  router.get("/:id", async (req, res) => {
    res.json(await existing(req.params.id));
  });

  router.post("/:id/label", async (req, res) => {
    const found = await existing(req.params.id);
    if (found.status !== "label_pending") return void res.json(found);
    try {
      res.json(await label(found));
    } catch (error) {
      req.log.warn(error, "no label for return %d", found.id);
      throw new HttpError(502, "carrier_unavailable", "The carrier cannot book a label now. Try again later.");
    }
  });

  router.post("/:id/received", async (req, res) => {
    const found = await existing(req.params.id);
    if (!(await returns.received(found.id))) {
      throw new HttpError(409, "not_awaited", `Return ${found.id} is not waiting for a parcel.`);
    }
    res.json(await existing(found.id));
  });

  return router;
}
