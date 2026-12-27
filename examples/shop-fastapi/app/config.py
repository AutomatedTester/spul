"""What differs from place to place: environment variables, or a .env file."""

from pathlib import Path
from typing import Annotated, Any

from psycopg.conninfo import make_conninfo
from pydantic import AfterValidator, SecretStr
from pydantic_settings import BaseSettings, SettingsConfigDict
from sqlalchemy import URL, make_url

HERE = Path(__file__).resolve().parent.parent


def with_psycopg(url: str) -> str:
    """Hosts give addresses such as postgres://, which SQLAlchemy does not know."""
    _, _, rest = url.partition("://")
    return f"postgresql+psycopg://{rest}"


class Settings(BaseSettings):
    model_config = SettingsConfigDict(env_file=HERE / ".env", extra="ignore")

    # Without one, the server is the one psql would use (PGHOST and so on).
    database_url: Annotated[str, AfterValidator(with_psycopg)] = "postgresql+psycopg:///shop"
    # The built pages.
    web_dir: Path = HERE.parent / "shop-react" / "dist"
    # Resend sends the receipts. Without a key they are only logged.
    resend_api_key: SecretStr | None = None
    mail_from: str = "Slow Morning Coffee <orders@slowmorning.example>"

    @property
    def database(self) -> URL:
        return make_url(self.database_url)

    @property
    def conninfo(self) -> str:
        """The same, for what connects without SQLAlchemy."""
        url = self.database
        parts: dict[str, Any] = {**url.translate_connect_args(username="user", database="dbname"), **url.query}
        return make_conninfo(**parts)


settings = Settings()
