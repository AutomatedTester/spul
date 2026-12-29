from http import HTTPStatus

import requests
from marshmallow import EXCLUDE, Schema, ValidationError, fields
from requests.adapters import HTTPAdapter
from urllib3.util import Retry

TIMEOUT = 5
# These may be over the next time.
PASSING = [HTTPStatus.TOO_MANY_REQUESTS, *range(500, 600)]


class Label(Schema):
    class Meta:
        unknown = EXCLUDE

    label_url = fields.Url(required=True)


class CarrierUnavailable(Exception):
    """The carrier did not book a label."""


class Carrier:
    def __init__(self, url: str, key: str) -> None:
        self.url = url
        self.session = requests.Session()
        self.session.headers["authorization"] = f"Bearer {key}"
        # Asked again with the same idempotency key, the carrier gives the
        # same label, so a POST can be tried again too. It does not wait for as
        # long as the carrier's Retry-After says: a customer waits for the answer.
        retry = Retry(
            total=2,
            backoff_factor=0.5,
            status_forcelist=PASSING,
            allowed_methods=None,
            respect_retry_after_header=False,
        )
        for scheme in ("https://", "http://"):
            self.session.mount(scheme, HTTPAdapter(max_retries=retry))

    def book_label(self, reference: str, email: str, pieces: int) -> str:
        """The URL of a label for a parcel. The same reference gets the same label."""
        try:
            response = self.session.post(
                f"{self.url}/v1/labels",
                json={"reference": reference, "email": email, "pieces": pieces},
                headers={"idempotency-key": reference},
                timeout=TIMEOUT,
            )
            response.raise_for_status()
            return Label().load(response.json())["label_url"]
        except (requests.RequestException, ValidationError) as error:
            raise CarrierUnavailable(f"no label for {reference}: {error!r}") from error
