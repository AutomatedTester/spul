module FormHelper
  # A labelled text field, with what is wrong with it said beside it and to
  # assistive technology.
  def labelled_text_field(form, attribute, label, **options)
    messages = form.object.errors[attribute]
    error_id = form.field_id(attribute, :error)
    invalid = { invalid: true, describedby: error_id } if messages.any?

    tag.div class: "field" do
      safe_join [
        form.label(attribute, label),
        form.text_field(attribute, aria: invalid, **options),
        (tag.p(messages.first, id: error_id, class: "field__error") if messages.any?)
      ]
    end
  end
end
