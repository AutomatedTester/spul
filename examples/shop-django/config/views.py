from django.http import HttpResponseServerError
from django.template.loader import render_to_string
from django.views.decorators.csrf import requires_csrf_token


@requires_csrf_token
def server_error(request):
    """Asks nothing of the database, which may be what went wrong. Only a page
    that was read can be read again: what was sent may have been done."""
    return HttpResponseServerError(render_to_string("500.html", {"again": request.method == "GET"}))
