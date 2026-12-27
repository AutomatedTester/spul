"""Sending email with Resend: https://resend.com/docs/api-reference/emails/send-email"""

import logging

import httpx

from app.config import settings

logger = logging.getLogger(__name__)


def send(*, to: str, subject: str, text: str, once: str) -> None:
    """Sends an email. A second one with the same `once` is not sent."""
    if not settings.resend_api_key:
        logger.info("To %s: %s\n\n%s", to, subject, text)
        return
    response = httpx.post(
        "https://api.resend.com/emails",
        headers={"Authorization": f"Bearer {settings.resend_api_key.get_secret_value()}", "Idempotency-Key": once},
        json={"from": settings.mail_from, "to": [to], "subject": subject, "text": text},
        timeout=10,
    )
    response.raise_for_status()
