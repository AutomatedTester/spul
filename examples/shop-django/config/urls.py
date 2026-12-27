from django.contrib import admin
from django.urls import include, path

urlpatterns = [
    path("", include("catalogue.urls")),
    path("", include("basket.urls")),
    path("", include("orders.urls")),
    path("admin/", admin.site.urls),
]

handler500 = "config.views.server_error"
