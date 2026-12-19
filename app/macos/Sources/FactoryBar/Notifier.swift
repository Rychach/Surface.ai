import FactoryCore
import UserNotifications

enum Notifier {
    static func requestPermission() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    static func needsYou(_ job: JobRow) {
        let content = UNMutableNotificationContent()
        content.title = "Factory needs you"
        content.body = "\(job.displayTitle) (\(job.id))"
        content.sound = .default
        let request = UNNotificationRequest(identifier: "needs-\(job.id)", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request)
    }
}
