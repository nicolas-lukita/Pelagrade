Pod::Spec.new do |s|
  s.name = 'pelagrade_media'
  s.version = '0.1.0'
  s.summary = 'Clips and photo picking for Pelagrade.'
  s.homepage = 'https://github.com/nicolas-lukita/Pelagrade'
  s.license = { :type => 'Proprietary', :text => 'All rights reserved.' }
  s.author = 'Pelagrade'
  s.source = { :path => '.' }
  s.source_files = 'pelagrade_media/Sources/pelagrade_media/**/*.swift'
  s.ios.dependency 'Flutter'
  s.osx.dependency 'FlutterMacOS'
  s.ios.deployment_target = '15.0'
  s.osx.deployment_target = '12.0'
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES' }
  s.swift_version = '5.0'
end
