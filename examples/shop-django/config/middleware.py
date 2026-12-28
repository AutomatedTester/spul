from django.utils.cache import add_never_cache_headers


def never_cached(get_response):
    """Every page says what is in the basket, so Back asks for it again. The
    answer to a form can't be asked for twice, and is kept."""

    def middleware(request):
        response = get_response(request)
        if request.method == "GET":
            add_never_cache_headers(response)
        return response

    return middleware
