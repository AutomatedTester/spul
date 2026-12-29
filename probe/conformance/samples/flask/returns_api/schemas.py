from marshmallow import Schema, ValidationError, fields, post_load, validate, validates

from .models import MAX_INT, Reason, Return, ReturnItem, Status

order_number = validate.Range(min=1, max=MAX_INT)


class ReturnItemSchema(Schema):
    # Postgres keeps no NUL in a text, nor half a surrogate pair.
    sku = fields.String(required=True, validate=validate.Regexp(r"[^\0\ud800-\udfff]+\Z", error="Not a product."))
    quantity = fields.Integer(required=True, strict=True, validate=validate.Range(min=1, max=99))


class ReturnSchema(Schema):
    id = fields.Integer(dump_only=True)
    order = fields.Integer(required=True, strict=True, validate=order_number)
    email = fields.Email(required=True)
    reason = fields.Enum(Reason, by_value=True, required=True)
    status = fields.Enum(Status, by_value=True, dump_only=True)
    label_url = fields.String(dump_only=True)
    items = fields.List(fields.Nested(ReturnItemSchema), required=True, validate=validate.Length(min=1))
    created_at = fields.DateTime(dump_only=True)
    received_at = fields.DateTime(dump_only=True)

    @validates("items")
    def each_product_once(self, items: list[dict], data_key: str) -> None:
        if len({item.get("sku") for item in items}) < len(items):
            raise ValidationError("Each product can be listed once.")

    @post_load
    def make(self, data: dict, **_: object) -> Return:
        items = [ReturnItem(**item) for item in data.pop("items")]
        return Return(items=items, **data)


class ReturnQuerySchema(Schema):
    order = fields.Integer(load_default=None, validate=order_number)
