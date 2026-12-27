import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {}

@objc(SceneDelegate)
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene, willConnectTo session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) {
        guard let scene = scene as? UIWindowScene else { return }
        let button = UIButton(type: .system)
        button.setTitle("Pay", for: .normal)
        let screen = UIViewController()
        screen.view.backgroundColor = .white
        button.frame = CGRect(x: 20, y: 200, width: 350, height: 44)
        screen.view.addSubview(button)
        let window = UIWindow(windowScene: scene)
        window.rootViewController = screen
        window.makeKeyAndVisible()
        self.window = window
    }
}
