"""The shop with a catalogue whose database does not answer."""

from django.db import OperationalError
from django.urls import path

from config.urls import handler500, urlpatterns

__all__ = ["handler500", "urlpatterns"]


def broken(request):
    raise OperationalError("the connection was refused")


urlpatterns = [path("", broken), *urlpatterns]
