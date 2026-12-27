require "test_helper"

# What happens when two requests for one basket are answered at once. Each
# thread has a connection of its own, so nothing here is in a transaction.
class ConcurrencyTest < ActiveSupport::TestCase
  self.use_transactional_tests = false

  teardown do
    OrderItem.delete_all
    Order.delete_all
  end

  test "a basket that is paid for in two tabs at once becomes one order" do
    orders = at_once(3) { checkout_for(Basket.find(baskets(:sams).id)).place }

    assert_equal 1, Order.count
    assert_equal [ Order.first ], orders.uniq
  end

  test "orders placed at once take a number each" do
    baskets = Array.new(3) { Basket.create!.tap { |basket| basket.add(products(:mug), 1) } }
    orders = at_once(3) { |i| checkout_for(baskets[i]).place }

    assert_equal [ 1001, 1002, 1003 ], orders.map(&:number).sort
  end

  test "nothing is lost when a product is added twice at once" do
    at_once(3) { Basket.find(baskets(:sams).id).add(products(:mug), 1) }

    assert_equal 5, basket_items(:two_mugs).reload.quantity
  end

  private
    def at_once(count)
      ready = Concurrent::CyclicBarrier.new(count)

      Array.new(count) do |i|
        Thread.new do
          ActiveRecord::Base.connection_pool.with_connection do
            ActiveRecord::Base.connection.execute("SELECT 1")
            ready.wait
            yield i
          end
        end
      end.map(&:value)
    end
end
